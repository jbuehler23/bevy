//! Queries for the entities that have, or do not have, a set of components, typed as text.
//!
//! [`parse_terms`] splits a text such as `Transform Camera3d !Visibility` on whitespace into
//! [`QueryTerm`]s: a name means an entity must have the component, and a name after `!` means it
//! must not. [`ComponentNames`] resolves each name to a component of a world, see
//! [`ComponentNames::find`] for the rule. [`ResolvedQuery`] holds the terms with what each resolved
//! to, [`QueryComponents::build`] turns the resolved component ids into a [`QueryState`] with
//! [`QueryBuilder`], and [`matching_entities`] runs it.
//!
//! Reading the names of a world's components costs as much as it has registered components, and
//! is only needed again when more are registered. Building a query costs as much as the world has
//! archetypes. Running it costs as much as the archetypes it matches hold entities, plus the
//! archetypes created since it last ran: it copies the id of each match and picks the ones with
//! the lowest indices with a selection. Leaving out the inspector's own entities costs a walk of
//! the inspector's UI, whatever the number of matches.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{
    component::{ComponentId, ComponentInfo},
    entity::Entity,
    observer::Observer,
    query::{QueryBuilder, QueryState},
    resource::{IsResource, IS_RESOURCE},
    system::SystemIdMarker,
    world::World,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_platform::collections::HashSet;
use bevy_utils::prelude::ShortName;

use crate::{archetypes::component_path, entity_tree::for_each_inspector_ui_entity};

/// The most candidates [`ResolvedQuery::problems`] names for one term.
pub const MAX_CANDIDATES: usize = 5;

/// The lowest [`FuzzyPattern::score`] at which [`ComponentNames::find`] takes a fuzzy match as a
/// guess. Scattered matches score lower and count as no match.
pub const MIN_GUESS_SCORE: f32 = 0.75;

/// The fewest characters a name needs before [`ComponentNames::find`] guesses from a fuzzy match.
/// A shorter name lists the components it could become instead, see [`TermMatch::Partial`].
pub const MIN_GUESS_LENGTH: usize = 3;

/// A term of an entity query: a component an entity must have, or must not have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryTerm {
    /// The component name as typed, without the `!`.
    pub name: String,
    /// Whether the entity must not have the component.
    pub without: bool,
}

/// Splits `text` on whitespace outside angle brackets into terms, so `Tagged<u8, u32>` stays one
/// term. A word starting with `!` is a term for a component the entity must not have.
pub fn parse_terms(text: &str) -> Vec<QueryTerm> {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut depth = 0usize;
    for c in text.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && depth == 0 => {
                if !word.is_empty() {
                    words.push(core::mem::take(&mut word));
                }
                continue;
            }
            _ => {}
        }
        word.push(c);
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
        .into_iter()
        .map(|word| match word.strip_prefix('!') {
            Some(name) => QueryTerm {
                name: name.to_string(),
                without: true,
            },
            None => QueryTerm {
                name: word,
                without: false,
            },
        })
        .collect()
}

/// What a component name resolved to, see [`ComponentNames::find`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermMatch {
    /// The name picks one component.
    Found {
        /// The component.
        id: ComponentId,
        /// The short name of the component, or its full path when another component has the same
        /// short name.
        name: String,
        /// Whether the component was picked as the best fuzzy match rather than by its name.
        guessed: bool,
    },
    /// No component matches the name.
    Missing,
    /// Several components match the name equally well. Holds their names, sorted.
    Ambiguous(Vec<String>),
    /// The name is too short to guess from and names no component by itself. Holds the names of
    /// the components it could become, best match first.
    Partial(Vec<String>),
}

struct NamedComponent {
    id: ComponentId,
    path: String,
    short: String,
    path_key: String,
    short_key: String,
}

/// The names of the components of a world, read once to resolve [`QueryTerm`]s.
///
/// Resources are left out, as types that require [`IsResource`], and so is data that is not
/// `Send` and `Sync`, since neither is a component of an ordinary entity. Both are told from the
/// registration of the type alone, so the names only go stale when more components are
/// registered, see [`is_current`](Self::is_current).
pub struct ComponentNames {
    components: Vec<NamedComponent>,
    registered: usize,
}

fn name_key(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn queryable(info: &ComponentInfo) -> bool {
    info.is_send_and_sync()
        && !info
            .required_components()
            .iter_ids()
            .any(|id| id == IS_RESOURCE)
}

impl ComponentNames {
    /// Reads the names of the registered components of `world`.
    pub fn read(world: &World) -> Self {
        let components = world
            .components()
            .iter_registered()
            .filter(|(_, info)| queryable(info))
            .map(|(id, _)| {
                let path = component_path(world, id);
                let short = ShortName(&path).to_string();
                NamedComponent {
                    id,
                    path_key: name_key(&path),
                    short_key: name_key(&short),
                    path,
                    short,
                }
            })
            .collect();
        Self {
            components,
            registered: world.components().num_registered(),
        }
    }

    /// Whether `world` has registered no component since these names were read.
    pub fn is_current(&self, world: &World) -> bool {
        world.components().num_registered() == self.registered
    }

    /// Resolves the component `name`, ignoring ASCII case and whitespace.
    ///
    /// These steps are tried in order, and the first that matches any component decides:
    /// the short name, the full type path, the end of the full type path after a `::`, and the
    /// best fuzzy match of the short name that scores at least [`MIN_GUESS_SCORE`]. Between equal
    /// fuzzy scores the shorter short name is the better match, and a fuzzy pick is marked as
    /// guessed. When several components match equally well, none is picked and they are named
    /// instead. A name shorter than [`MIN_GUESS_LENGTH`] is not guessed from.
    pub fn find(&self, name: &str) -> TermMatch {
        let key = name_key(name);
        if key.is_empty() {
            return TermMatch::Missing;
        }
        let tail = format!("::{key}");
        let steps: [&dyn Fn(&NamedComponent) -> bool; 3] = [
            &|component| component.short_key == key,
            &|component| component.path_key == key,
            &|component| component.path_key.ends_with(&tail),
        ];
        for step in steps {
            let found: Vec<&NamedComponent> = self.components.iter().filter(|c| step(c)).collect();
            if !found.is_empty() {
                return self.pick(found, false);
            }
        }
        let pattern = FuzzyPattern::new(&key);
        let mut ranked: Vec<(f32, usize, &NamedComponent)> = self
            .components
            .iter()
            .filter_map(|component| {
                let score = pattern
                    .score(&component.short)
                    .filter(|score| *score >= MIN_GUESS_SCORE)?;
                Some((score, component.short_key.chars().count(), component))
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then(a.1.cmp(&b.1))
                .then_with(|| a.2.short.cmp(&b.2.short))
        });
        let Some(&(score, length, _)) = ranked.first() else {
            return TermMatch::Missing;
        };
        if key.chars().count() < MIN_GUESS_LENGTH {
            let found: Vec<&NamedComponent> = ranked.iter().map(|(.., c)| *c).collect();
            return TermMatch::Partial(self.names_of(&found));
        }
        let best: Vec<&NamedComponent> = ranked
            .iter()
            .take_while(|(s, l, _)| *s == score && *l == length)
            .map(|(.., c)| *c)
            .collect();
        self.pick(best, true)
    }

    fn pick(&self, found: Vec<&NamedComponent>, guessed: bool) -> TermMatch {
        if let [component] = found[..] {
            return TermMatch::Found {
                id: component.id,
                name: self.display_name(component),
                guessed,
            };
        }
        let mut names = self.names_of(&found);
        names.sort();
        names.dedup();
        TermMatch::Ambiguous(names)
    }

    fn names_of(&self, found: &[&NamedComponent]) -> Vec<String> {
        found
            .iter()
            .map(|component| {
                match found
                    .iter()
                    .any(|other| other.id != component.id && other.short == component.short)
                {
                    true => component.path.clone(),
                    false => component.short.clone(),
                }
            })
            .collect()
    }

    fn display_name(&self, component: &NamedComponent) -> String {
        match self
            .components
            .iter()
            .any(|other| other.id != component.id && other.short_key == component.short_key)
        {
            true => component.path.clone(),
            false => component.short.clone(),
        }
    }

    /// The shortest term that resolves to component `id` by name: its short name, or else its full
    /// type path, without whitespace. `None` for a component left out of the names.
    pub fn term_for(&self, id: ComponentId) -> Option<String> {
        let component = self
            .components
            .iter()
            .find(|component| component.id == id)?;
        [&component.short, &component.path]
            .into_iter()
            .map(|name| {
                name.chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .find(|term| {
                matches!(
                    self.find(term),
                    TermMatch::Found { id: found, guessed: false, .. } if found == id
                )
            })
    }
}

/// A [`QueryTerm`] and what its name resolved to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTerm {
    /// The term as typed.
    pub term: QueryTerm,
    /// What its name resolved to.
    pub found: TermMatch,
}

/// The terms of a query text, each resolved to a component.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedQuery {
    /// The terms in the order they were typed.
    pub terms: Vec<ResolvedTerm>,
}

impl ResolvedQuery {
    /// Parses `text` with [`parse_terms`] and resolves each term with `names`.
    pub fn resolve(names: &ComponentNames, text: &str) -> Self {
        Self {
            terms: parse_terms(text)
                .into_iter()
                .map(|term| ResolvedTerm {
                    found: names.find(&term.name),
                    term,
                })
                .collect(),
        }
    }

    /// Whether the text had no terms.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    fn found(&self, without: bool) -> Vec<(ComponentId, String)> {
        let mut found: Vec<(ComponentId, String)> = Vec::new();
        for term in self
            .terms
            .iter()
            .filter(|term| term.term.without == without)
        {
            if let TermMatch::Found { id, name, guessed } = &term.found
                && !found.iter().any(|(seen, _)| seen == id)
            {
                let name = match guessed {
                    true => format!("{name} (from \"{}\")", term.term.name),
                    false => name.clone(),
                };
                found.push((*id, name));
            }
        }
        found
    }

    /// The names of the components that are both required and excluded.
    pub fn contradictions(&self) -> Vec<String> {
        let without = self.found(true);
        self.terms
            .iter()
            .filter(|term| !term.term.without)
            .filter_map(|term| match &term.found {
                TermMatch::Found { id, name, .. }
                    if without.iter().any(|(excluded, _)| excluded == id) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .fold(Vec::new(), |mut names, name| {
                if !names.contains(&name) {
                    names.push(name);
                }
                names
            })
    }

    /// The components of the query, or `None` when it has no terms, a term did not resolve, or a
    /// component is both required and excluded.
    pub fn components(&self) -> Option<QueryComponents> {
        if self.terms.is_empty()
            || self
                .terms
                .iter()
                .any(|term| !matches!(term.found, TermMatch::Found { .. }))
            || !self.contradictions().is_empty()
        {
            return None;
        }
        let ids = |without| {
            let mut ids: Vec<ComponentId> =
                self.found(without).into_iter().map(|(id, _)| id).collect();
            ids.sort();
            ids
        };
        Some(QueryComponents {
            with: ids(false),
            without: ids(true),
        })
    }

    /// The resolved terms as text, each component once, such as
    /// `with Transform, Camera3d; without Visibility`. A guessed component is followed by the name
    /// typed, as in `Transform (from "trnsfrm")`.
    pub fn summary(&self) -> String {
        [("with", self.found(false)), ("without", self.found(true))]
            .into_iter()
            .filter(|(_, found)| !found.is_empty())
            .map(|(kind, found)| {
                let names: Vec<String> = found.into_iter().map(|(_, name)| name).collect();
                format!("{kind} {}", names.join(", "))
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// A line for each term that did not resolve, naming at most [`MAX_CANDIDATES`] candidates,
    /// and for each component both required and excluded.
    pub fn problems(&self) -> Vec<String> {
        let candidates = |names: &[String]| {
            let mut line = names
                .iter()
                .take(MAX_CANDIDATES)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if names.len() > MAX_CANDIDATES {
                line.push_str(&format!(" and {} more", names.len() - MAX_CANDIDATES));
            }
            line
        };
        let mut lines: Vec<String> = Vec::new();
        for term in &self.terms {
            let typed = match term.term.without {
                true => format!("!{}", term.term.name),
                false => term.term.name.clone(),
            };
            let line = match &term.found {
                TermMatch::Found { .. } => continue,
                TermMatch::Missing if term.term.name.is_empty() => {
                    format!("\"{typed}\" names no component")
                }
                TermMatch::Missing => format!("\"{typed}\" matches no component"),
                TermMatch::Ambiguous(names) => {
                    format!("\"{typed}\" matches {}", candidates(names))
                }
                TermMatch::Partial(names) => {
                    format!(
                        "\"{typed}\" is too short to guess from: {}",
                        candidates(names)
                    )
                }
            };
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        lines.extend(
            self.contradictions()
                .into_iter()
                .map(|name| format!("{name} is both required and excluded")),
        );
        lines
    }
}

/// The component ids of a fully resolved query, sorted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryComponents {
    /// The components an entity must have.
    pub with: Vec<ComponentId>,
    /// The components an entity must not have.
    pub without: Vec<ComponentId>,
}

impl QueryComponents {
    /// Builds the query of these components in `world` with [`QueryBuilder::with_id`] and
    /// [`QueryBuilder::without_id`]. It also leaves out the engine's bookkeeping entities, those
    /// with [`IsResource`], [`Observer`] or [`SystemIdMarker`], unless [`with`](Self::with) names
    /// that component. Disabled entities are left out as by any query, unless `with` names the
    /// disabling component.
    pub fn build(&self, world: &mut World) -> QueryState<Entity> {
        let internal = [
            world.register_component::<IsResource>(),
            world.register_component::<Observer>(),
            world.register_component::<SystemIdMarker>(),
        ];
        let mut builder = QueryBuilder::<Entity>::new(world);
        for id in &self.with {
            builder.with_id(*id);
        }
        for id in &self.without {
            builder.without_id(*id);
        }
        for id in internal {
            if !self.with.contains(&id) && !self.without.contains(&id) {
                builder.without_id(id);
            }
        }
        builder.build()
    }
}

/// The entities a query matched, see [`matching_entities`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntityMatches {
    /// The matched entities with the lowest indices, sorted by index.
    pub entities: Vec<Entity>,
    /// The number of matched entities.
    pub total: usize,
}

/// Runs `query` on `world`, leaving out the inspector's own UI entities, and keeps the `limit`
/// matched entities with the lowest indices.
///
/// The inspector's entities among the matches are found by walking the inspector's UI, so the
/// matches themselves are only copied and partly sorted, see the [module docs](self).
pub fn matching_entities(
    world: &World,
    query: &mut QueryState<Entity>,
    limit: usize,
) -> EntityMatches {
    let mut entities: Vec<Entity> = query.iter(world).collect();
    let mut inspector: HashSet<Entity> = HashSet::default();
    for_each_inspector_ui_entity(world, |entity| {
        if query.get_manual(world, entity.id()).is_ok() {
            inspector.insert(entity.id());
        }
    });
    let total = entities.len() - inspector.len();
    let kept = (limit + inspector.len()).min(entities.len());
    if kept < entities.len() {
        match kept {
            0 => entities.clear(),
            kept => {
                entities.select_nth_unstable_by_key(kept - 1, |entity| entity.index_u32());
                entities.truncate(kept);
            }
        }
    }
    entities.sort_unstable_by_key(|entity| entity.index_u32());
    if !inspector.is_empty() {
        entities.retain(|entity| !inspector.contains(entity));
    }
    entities.truncate(limit);
    EntityMatches { entities, total }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity_tree::InspectorUi;
    use bevy_ecs::{component::Component, hierarchy::ChildOf, reflect::AppTypeRegistry};
    use bevy_reflect::Reflect;
    use bevy_ui_widgets::popover::PopoverAnchor;

    #[derive(Component)]
    struct Health;

    #[derive(Component)]
    struct Armor;

    #[derive(Component)]
    struct HealthBar;

    #[derive(Component)]
    #[component(storage = "SparseSet")]
    struct Stunned;

    mod other {
        #[derive(bevy_ecs::component::Component)]
        pub struct Health;
    }

    #[derive(bevy_ecs::resource::Resource)]
    struct Score;

    #[derive(bevy_ecs::resource::Resource)]
    struct Lives;

    #[derive(Component)]
    struct Tagged<A: Send + Sync + 'static, B: Send + Sync + 'static>(A, B);

    fn found(world: &World, name: &str) -> TermMatch {
        ComponentNames::read(world).find(name)
    }

    fn found_id(world: &World, name: &str) -> Option<ComponentId> {
        match found(world, name) {
            TermMatch::Found { id, .. } => Some(id),
            _ => None,
        }
    }

    fn query(world: &mut World, text: &str, limit: usize) -> EntityMatches {
        let names = ComponentNames::read(world);
        let components = ResolvedQuery::resolve(&names, text).components().unwrap();
        let mut state = components.build(world);
        matching_entities(world, &mut state, limit)
    }

    #[test]
    fn words_split_into_terms_and_a_bang_means_without() {
        assert_eq!(
            parse_terms("  Transform  !Visibility camera3d "),
            [
                QueryTerm {
                    name: "Transform".into(),
                    without: false
                },
                QueryTerm {
                    name: "Visibility".into(),
                    without: true
                },
                QueryTerm {
                    name: "camera3d".into(),
                    without: false
                },
            ]
        );
        assert!(parse_terms("   ").is_empty());
    }

    #[test]
    fn a_short_name_resolves_ignoring_case() {
        let mut world = World::new();
        let armor = world.register_component::<Armor>();
        assert_eq!(
            found(&world, "aRMOR"),
            TermMatch::Found {
                id: armor,
                name: "Armor".into(),
                guessed: false
            }
        );
        assert_eq!(found(&world, "Zebra"), TermMatch::Missing);
        assert_eq!(found(&world, ""), TermMatch::Missing);
    }

    #[test]
    fn two_components_with_one_short_name_need_a_path() {
        let mut world = World::new();
        let health = world.register_component::<Health>();
        let other = world.register_component::<other::Health>();
        let armor = world.register_component::<Armor>();
        let TermMatch::Ambiguous(names) = found(&world, "health") else {
            panic!("expected two candidates");
        };
        assert_eq!(names.len(), 2);
        assert!(names.iter().all(|name| name.contains("::")));
        assert_eq!(found_id(&world, "other::Health"), Some(other));
        assert_eq!(found_id(&world, "tests::Health"), Some(health));
        let names = ComponentNames::read(&world);
        assert!(names.term_for(health).unwrap().ends_with("tests::Health"));
        assert_eq!(names.term_for(armor), Some("Armor".into()));
    }

    #[test]
    fn a_scattered_match_is_no_guess() {
        let mut world = World::new();
        world.register_component::<HealthBar>();
        assert_eq!(found(&world, "hlbr"), TermMatch::Missing);
        assert!(FuzzyPattern::new("hlbr").score("HealthBar").is_some());
    }

    #[test]
    fn a_misspelling_resolves_to_the_single_best_match_as_a_guess() {
        let mut world = World::new();
        let armor = world.register_component::<Armor>();
        world.register_component::<Health>();
        let health = world.component_id::<Health>().unwrap();
        world.register_component::<HealthBar>();
        assert_eq!(found_id(&world, "helth"), Some(health));
        assert_eq!(
            found(&world, "armr"),
            TermMatch::Found {
                id: armor,
                name: "Armor".into(),
                guessed: true
            }
        );
    }

    #[test]
    fn equally_good_fuzzy_matches_are_named_and_resolve_nothing() {
        let mut world = World::new();
        let health = world.register_component::<Health>();
        world.register_component::<HealthBar>();
        let other = world.register_component::<other::Health>();
        let mut expected = alloc::vec![
            component_path(&world, health),
            component_path(&world, other)
        ];
        expected.sort();
        assert_eq!(found(&world, "heal"), TermMatch::Ambiguous(expected));
    }

    #[test]
    fn resources_are_not_components_to_query() {
        let mut world = World::new();
        world.insert_resource(Score);
        assert_eq!(found(&world, "Score"), TermMatch::Missing);
    }

    #[test]
    fn a_resource_registered_but_absent_or_removed_is_no_component() {
        let mut world = World::new();
        world.register_component::<Lives>();
        assert!(world
            .resource_entities()
            .get(world.component_id::<Lives>().unwrap())
            .is_none());
        assert_eq!(found(&world, "Lives"), TermMatch::Missing);
        let health = world.register_component::<Health>();
        assert_eq!(found_id(&world, "health"), Some(health));

        world.insert_resource(Score);
        world.remove_resource::<Score>();
        let names = ComponentNames::read(&world);
        assert_eq!(names.find("Score"), TermMatch::Missing);
        world.insert_resource(Score);
        assert_eq!(names.find("Score"), TermMatch::Missing);
        assert!(names.is_current(&world));
    }

    #[test]
    fn a_full_path_names_one_of_two_same_named_components_exactly() {
        mod game {
            #[derive(bevy_ecs::component::Component, bevy_reflect::Reflect)]
            #[type_path = "game"]
            pub struct Health;
        }
        mod my_game {
            #[derive(bevy_ecs::component::Component, bevy_reflect::Reflect)]
            #[type_path = "my::game"]
            pub struct Health;
        }
        let mut world = World::new();
        world.init_resource::<AppTypeRegistry>();
        {
            let mut registry = world.resource::<AppTypeRegistry>().write();
            registry.register::<game::Health>();
            registry.register::<my_game::Health>();
        }
        let first = world.register_component::<game::Health>();
        let second = world.register_component::<my_game::Health>();
        assert_eq!(found_id(&world, "game::Health"), Some(first));
        assert_eq!(found_id(&world, "my::game::Health"), Some(second));
        assert!(matches!(found(&world, "Health"), TermMatch::Ambiguous(_)));
        let names = ComponentNames::read(&world);
        assert_eq!(names.term_for(first), Some("game::Health".into()));
        assert_eq!(names.term_for(second), Some("my::game::Health".into()));
    }

    #[test]
    fn a_generic_name_resolves_typed_with_or_without_spaces() {
        let mut world = World::new();
        let tagged = world.register_component::<Tagged<u8, u32>>();
        let names = ComponentNames::read(&world);
        for text in ["Tagged<u8, u32>", "tagged<u8,u32>", "!Tagged< u8 , u32 >"] {
            let resolved = ResolvedQuery::resolve(&names, text);
            assert_eq!(resolved.terms.len(), 1, "{text}");
            assert!(
                matches!(resolved.terms[0].found, TermMatch::Found { id, guessed: false, .. } if id == tagged),
                "{text}"
            );
        }
        assert_eq!(names.term_for(tagged), Some("Tagged<u8,u32>".into()));
    }

    #[test]
    fn a_name_too_short_to_guess_lists_what_it_could_become() {
        let mut world = World::new();
        world.register_component::<Health>();
        world.register_component::<HealthBar>();
        world.register_component::<Armor>();
        let TermMatch::Partial(names) = found(&world, "he") else {
            panic!("expected candidates");
        };
        assert_eq!(names, ["Health", "HealthBar"]);
        assert!(matches!(found(&world, "a"), TermMatch::Partial(_)));
        assert!(matches!(
            found(&world, "hea"),
            TermMatch::Found { guessed: true, .. }
        ));
        let names = ComponentNames::read(&world);
        assert_eq!(
            ResolvedQuery::resolve(&names, "he").problems(),
            ["\"he\" is too short to guess from: Health, HealthBar"]
        );
    }

    #[test]
    fn a_component_required_and_excluded_is_a_problem_and_a_repeat_is_listed_once() {
        let mut world = World::new();
        world.register_component::<Health>();
        world.register_component::<Armor>();
        let names = ComponentNames::read(&world);
        let resolved = ResolvedQuery::resolve(&names, "Health health !Armor !armor");
        assert_eq!(resolved.summary(), "with Health; without Armor");
        assert!(resolved.problems().is_empty());
        assert!(resolved.components().is_some());

        let resolved = ResolvedQuery::resolve(&names, "Health !Health Health");
        assert_eq!(
            resolved.problems(),
            ["Health is both required and excluded"]
        );
        assert_eq!(resolved.components(), None);
    }

    #[test]
    fn registered_names_come_from_the_type_registry() {
        #[derive(Component, Reflect)]
        struct Lamp;
        let mut world = World::new();
        world.init_resource::<AppTypeRegistry>();
        world
            .resource::<AppTypeRegistry>()
            .write()
            .register::<Lamp>();
        let lamp = world.register_component::<Lamp>();
        assert_eq!(found_id(&world, "lamp"), Some(lamp));
    }

    #[test]
    fn the_summary_and_problems_describe_each_term() {
        let mut world = World::new();
        world.register_component::<Health>();
        world.register_component::<Armor>();
        world.register_component::<Stunned>();
        let names = ComponentNames::read(&world);
        let resolved = ResolvedQuery::resolve(&names, "health stuned !Armor");
        assert_eq!(
            resolved.summary(),
            "with Health, Stunned (from \"stuned\"); without Armor"
        );
        assert!(resolved.problems().is_empty());
        assert!(resolved.components().is_some());

        let resolved = ResolvedQuery::resolve(&names, "Health !Zebra !");
        assert_eq!(resolved.summary(), "with Health");
        assert_eq!(
            resolved.problems(),
            [
                "\"!Zebra\" matches no component",
                "\"!\" names no component"
            ]
        );
        assert_eq!(resolved.components(), None);
        assert_eq!(ResolvedQuery::resolve(&names, " ").components(), None);
    }

    #[test]
    fn the_query_keeps_entities_with_and_without_components_sorted_by_index() {
        let mut world = World::new();
        let a = world.spawn((Health, Armor)).id();
        let b = world.spawn(Health).id();
        let c = world.spawn((Health, Stunned)).id();
        world.spawn(Armor);
        let d = world.spawn((Health, Armor, Stunned)).id();

        assert_eq!(query(&mut world, "Health", 10).entities, [a, b, c, d]);
        assert_eq!(query(&mut world, "Health !Armor", 10).entities, [b, c]);
        assert_eq!(query(&mut world, "Stunned armor", 10).entities, [d]);
        assert_eq!(
            query(&mut world, "Health health", 10).entities,
            [a, b, c, d]
        );
    }

    #[test]
    fn matches_past_the_limit_are_counted_and_the_lowest_indices_kept() {
        let mut world = World::new();
        let spawned: Vec<Entity> = (0..20).map(|_| world.spawn(Health).id()).collect();
        world.despawn(spawned[3]);
        let late = world.spawn((Health, Armor)).id();
        let matches = query(&mut world, "Health", 5);
        assert_eq!(matches.total, 20);
        let mut expected: Vec<Entity> = spawned
            .iter()
            .copied()
            .filter(|entity| *entity != spawned[3])
            .chain([late])
            .collect();
        expected.sort_by_key(|entity| entity.index_u32());
        expected.truncate(5);
        assert_eq!(matches.entities, expected);
    }

    #[test]
    fn bookkeeping_entities_are_left_out_unless_named() {
        let mut world = World::new();
        world.register_component::<Armor>();
        let plain = world.spawn(Health).id();
        let system = world.register_system(|| {}).entity();
        world.insert_resource(Score);
        let score = world.resource_entity::<Score>().unwrap();
        let observer = world
            .add_observer(|_: bevy_ecs::observer::On<bevy_ecs::lifecycle::Add<Armor>>| {})
            .id();
        world.flush();

        let all = query(&mut world, "!Armor", 1000).entities;
        assert_eq!(all, [plain]);
        assert!(query(&mut world, "IsResource", 1000)
            .entities
            .contains(&score));
        assert!(!query(&mut world, "IsResource", 1000)
            .entities
            .contains(&observer));
        assert!(query(&mut world, "Observer", 1000)
            .entities
            .contains(&observer));
        assert!(!query(&mut world, "Observer", 1000)
            .entities
            .contains(&score));
        assert_eq!(query(&mut world, "SystemIdMarker", 1000).entities, [system]);
    }

    #[test]
    fn disabled_entities_are_listed_only_when_named() {
        let mut world = World::new();
        let active = world.spawn(Health).id();
        let disabled = world
            .spawn((Health, bevy_ecs::entity_disabling::Disabled))
            .id();
        assert_eq!(query(&mut world, "Health", 100).entities, [active]);
        assert_eq!(
            query(&mut world, "Health Disabled", 100).entities,
            [disabled]
        );
    }

    #[test]
    fn inspector_entities_and_their_popups_are_left_out_of_the_count_and_the_rows() {
        let mut world = World::new();
        let panel = world.spawn(InspectorUi).id();
        let mut inspector: Vec<Entity> = (0..4)
            .map(|_| world.spawn((Health, ChildOf(panel))).id())
            .collect();
        let popup = world
            .spawn((Health, PopoverAnchor::Entity(inspector[0])))
            .id();
        inspector.push(world.spawn((Health, ChildOf(popup))).id());
        inspector.push(popup);
        let app: Vec<Entity> = (0..5).map(|_| world.spawn(Health).id()).collect();
        let app_popup = world.spawn((Health, PopoverAnchor::Entity(app[0]))).id();

        let matches = query(&mut world, "Health", 3);
        assert_eq!(matches.total, 6);
        assert_eq!(matches.entities, app[..3]);
        let matches = query(&mut world, "Health", 100);
        assert_eq!(matches.entities.len(), 6);
        assert!(matches.entities.contains(&app_popup));
        assert!(inspector
            .iter()
            .all(|entity| !matches.entities.contains(entity)));
    }

    #[test]
    fn a_query_built_once_follows_spawns_and_new_archetypes() {
        let mut world = World::new();
        let first = world.spawn(Health).id();
        let components = ResolvedQuery::resolve(&ComponentNames::read(&world), "Health")
            .components()
            .unwrap();
        let mut state = components.build(&mut world);
        assert_eq!(matching_entities(&world, &mut state, 10).entities, [first]);
        let second = world.spawn((Health, Stunned)).id();
        assert_eq!(
            matching_entities(&world, &mut state, 10).entities,
            [first, second]
        );
        let names = ComponentNames::read(&world);
        assert!(names.is_current(&world));
        world.register_component::<Armor>();
        assert!(!names.is_current(&world));
    }
}
