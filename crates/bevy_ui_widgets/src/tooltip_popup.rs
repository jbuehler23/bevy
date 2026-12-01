//! A headless tooltip popup, placed next to an anchor with [`Popover`].

use accesskit::{NodeId, Role};
use bevy_a11y::AccessibilityNode;
use bevy_app::{App, Plugin, PostUpdate};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    hierarchy::{ChildOf, Children},
    lifecycle::Remove,
    observer::On,
    query::{Changed, With},
    reflect::ReflectComponent,
    schedule::IntoScheduleConfigs,
    system::{Commands, Query},
    world::EntityWorldMut,
};
use bevy_picking::Pickable;
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_ui::{GlobalZIndex, OverrideClip};

use crate::popover::{
    position_popover, Popover, PopoverAlign, PopoverAnchor, PopoverPlacement, PopoverSide,
};

/// The [`GlobalZIndex`] of tooltip popups, which puts them above menus and other popups.
pub const TOOLTIP_Z_INDEX: i32 = 300;

const TOOLTIP_WINDOW_MARGIN: f32 = 4.0;

/// A popup that shows a tooltip next to the anchor given by [`PopoverAnchor`].
///
/// It is placed by [`TooltipPopup::popover`], drawn above other popups and outside any clipping
/// container, and every node in it ignores the pointer. An anchor entity with an
/// [`AccessibilityNode`] is described by the tooltip.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
#[require(
    Popover,
    PopoverAnchor,
    Pickable::IGNORE,
    GlobalZIndex(TOOLTIP_Z_INDEX),
    OverrideClip,
    AccessibilityNode(accesskit::Node::new(Role::Tooltip))
)]
pub struct TooltipPopup {
    /// The side of the anchor where the tooltip is shown when there is room for it.
    pub side: PopoverSide,
    /// The distance between the anchor and the tooltip, in logical pixels.
    pub gap: f32,
}

impl Default for TooltipPopup {
    fn default() -> Self {
        Self {
            side: PopoverSide::Top,
            gap: 4.0,
        }
    }
}

impl TooltipPopup {
    /// The [`Popover`] placements for this tooltip. The tooltip is centered on the preferred side
    /// when it fits, then aligned with either end of the anchor, then the same on the opposite side.
    pub fn popover(&self) -> Popover {
        let mut positions = Vec::with_capacity(6);
        for side in [self.side, self.side.mirror()] {
            for align in [PopoverAlign::Center, PopoverAlign::Start, PopoverAlign::End] {
                positions.push(PopoverPlacement {
                    side,
                    align,
                    gap: self.gap,
                });
            }
        }
        Popover {
            positions,
            window_margin: TOOLTIP_WINDOW_MARGIN,
        }
    }
}

fn sync_tooltip_popover(
    mut q_tooltips: Query<(&TooltipPopup, &mut Popover), Changed<TooltipPopup>>,
) {
    for (tooltip, mut popover) in q_tooltips.iter_mut() {
        let updated = tooltip.popover();
        if *popover != updated {
            *popover = updated;
        }
    }
}

fn make_tooltip_content_unpickable(
    q_tooltips: Query<Entity, With<TooltipPopup>>,
    q_children: Query<&Children>,
    q_pickable: Query<Option<&Pickable>>,
    mut commands: Commands,
) {
    for tooltip in q_tooltips.iter() {
        for descendant in q_children.iter_descendants(tooltip) {
            if let Ok(pickable) = q_pickable.get(descendant)
                && pickable != Some(&Pickable::IGNORE)
            {
                commands.entity(descendant).try_insert(Pickable::IGNORE);
            }
        }
    }
}

/// The anchor whose accessibility node lists this tooltip in its `described_by` relation.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
struct TooltipDescribes(Entity);

fn add_description(commands: &mut Commands, anchor: Entity, id: NodeId) {
    commands
        .entity(anchor)
        .queue_silenced(move |mut entity: EntityWorldMut| {
            if let Some(mut node) = entity.get_mut::<AccessibilityNode>()
                && !node.described_by().contains(&id)
            {
                node.push_described_by(id);
            }
        });
}

fn remove_description(commands: &mut Commands, anchor: Entity, id: NodeId) {
    commands
        .entity(anchor)
        .queue_silenced(move |mut entity: EntityWorldMut| {
            if let Some(mut node) = entity.get_mut::<AccessibilityNode>()
                && node.described_by().contains(&id)
            {
                let remaining: Vec<NodeId> = node
                    .described_by()
                    .iter()
                    .copied()
                    .filter(|other| *other != id)
                    .collect();
                node.set_described_by(remaining);
            }
        });
}

fn update_tooltip_descriptions(
    q_tooltips: Query<
        (
            Entity,
            &PopoverAnchor,
            Option<&ChildOf>,
            Option<&TooltipDescribes>,
        ),
        With<TooltipPopup>,
    >,
    mut commands: Commands,
) {
    for (tooltip, anchor, parent, describes) in q_tooltips.iter() {
        let anchor = match anchor {
            PopoverAnchor::Parent => parent.map(ChildOf::parent),
            PopoverAnchor::Entity(anchor) => Some(*anchor),
            PopoverAnchor::Point(_) => None,
        };
        let id = NodeId(tooltip.to_bits());
        let previous = describes.map(|describes| describes.0);
        if previous != anchor {
            if let Some(previous) = previous {
                remove_description(&mut commands, previous, id);
            }
            match anchor {
                Some(anchor) => commands.entity(tooltip).insert(TooltipDescribes(anchor)),
                None => commands.entity(tooltip).remove::<TooltipDescribes>(),
            };
        }
        if let Some(anchor) = anchor {
            add_description(&mut commands, anchor, id);
        }
    }
}

fn remove_tooltip_description(
    remove: On<Remove<TooltipPopup>>,
    q_describes: Query<&TooltipDescribes>,
    mut commands: Commands,
) {
    let tooltip = remove.entity;
    if let Ok(describes) = q_describes.get(tooltip) {
        remove_description(&mut commands, describes.0, NodeId(tooltip.to_bits()));
        commands.entity(tooltip).try_remove::<TooltipDescribes>();
    }
}

/// Plugin that adds the systems and observers for [`TooltipPopup`].
pub struct TooltipPopupPlugin;

impl Plugin for TooltipPopupPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (
                sync_tooltip_popover.before(position_popover),
                make_tooltip_content_unpickable,
                update_tooltip_descriptions,
            ),
        )
        .add_observer(remove_tooltip_description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(TooltipPopupPlugin);
        app
    }

    fn described_by(app: &App, entity: Entity) -> Vec<NodeId> {
        app.world()
            .get::<AccessibilityNode>(entity)
            .unwrap()
            .described_by()
            .to_vec()
    }

    #[test]
    fn tooltip_has_the_tooltip_role() {
        let mut app = app();
        let tooltip = app.world_mut().spawn(TooltipPopup::default()).id();
        app.update();
        let node = app.world().get::<AccessibilityNode>(tooltip).unwrap();
        assert_eq!(node.role(), Role::Tooltip);
    }

    #[test]
    fn tooltip_does_not_block_picking() {
        let mut app = app();
        let tooltip = app.world_mut().spawn(TooltipPopup::default()).id();
        let child = app
            .world_mut()
            .spawn((Pickable::default(), ChildOf(tooltip)))
            .id();
        let grandchild = app.world_mut().spawn(ChildOf(child)).id();
        app.update();
        for entity in [tooltip, child, grandchild] {
            let pickable = app.world().get::<Pickable>(entity).unwrap();
            assert!(!pickable.should_block_lower);
            assert!(!pickable.is_hoverable);
        }
    }

    #[test]
    fn tooltip_prefers_its_side_then_shifts_then_flips() {
        let mut app = app();
        let tooltip = app
            .world_mut()
            .spawn(TooltipPopup {
                side: PopoverSide::Left,
                gap: 6.0,
            })
            .id();
        app.update();
        let popover = app.world().get::<Popover>(tooltip).unwrap();
        let placements: Vec<_> = popover
            .positions
            .iter()
            .map(|p| (p.side, p.align))
            .collect();
        assert_eq!(
            placements,
            vec![
                (PopoverSide::Left, PopoverAlign::Center),
                (PopoverSide::Left, PopoverAlign::Start),
                (PopoverSide::Left, PopoverAlign::End),
                (PopoverSide::Right, PopoverAlign::Center),
                (PopoverSide::Right, PopoverAlign::Start),
                (PopoverSide::Right, PopoverAlign::End),
            ]
        );
        assert!(popover.positions.iter().all(|p| p.gap == 6.0));
    }

    #[test]
    fn anchor_is_described_by_its_tooltip() {
        let mut app = app();
        let anchor = app
            .world_mut()
            .spawn(AccessibilityNode(accesskit::Node::new(Role::Button)))
            .id();
        let tooltip = app
            .world_mut()
            .spawn((TooltipPopup::default(), PopoverAnchor::Entity(anchor)))
            .id();
        let child_tooltip = app
            .world_mut()
            .spawn((TooltipPopup::default(), ChildOf(anchor)))
            .id();
        app.update();
        assert_eq!(
            described_by(&app, anchor),
            vec![NodeId(tooltip.to_bits()), NodeId(child_tooltip.to_bits())]
        );

        app.world_mut().entity_mut(tooltip).despawn();
        app.update();
        assert_eq!(
            described_by(&app, anchor),
            vec![NodeId(child_tooltip.to_bits())]
        );
    }

    fn button(app: &mut App) -> Entity {
        app.world_mut()
            .spawn(AccessibilityNode(accesskit::Node::new(Role::Button)))
            .id()
    }

    #[test]
    fn description_waits_for_the_anchor_accessibility_node() {
        let mut app = app();
        let anchor = app.world_mut().spawn_empty().id();
        let tooltip = app
            .world_mut()
            .spawn((TooltipPopup::default(), PopoverAnchor::Entity(anchor)))
            .id();
        app.update();
        app.update();
        app.world_mut()
            .entity_mut(anchor)
            .insert(AccessibilityNode(accesskit::Node::new(Role::Button)));
        app.update();
        assert_eq!(described_by(&app, anchor), vec![NodeId(tooltip.to_bits())]);
    }

    #[test]
    fn description_follows_anchor_changes_and_parent_loss() {
        let mut app = app();
        let first = button(&mut app);
        let second = button(&mut app);
        let tooltip = app
            .world_mut()
            .spawn((TooltipPopup::default(), ChildOf(first)))
            .id();
        let id = NodeId(tooltip.to_bits());
        app.update();
        assert_eq!(described_by(&app, first), vec![id]);

        app.world_mut()
            .entity_mut(tooltip)
            .insert(PopoverAnchor::Entity(second));
        app.update();
        assert!(described_by(&app, first).is_empty());
        assert_eq!(described_by(&app, second), vec![id]);

        app.world_mut()
            .entity_mut(tooltip)
            .insert(PopoverAnchor::Parent);
        app.update();
        assert!(described_by(&app, second).is_empty());
        assert_eq!(described_by(&app, first), vec![id]);

        app.world_mut().entity_mut(tooltip).remove::<ChildOf>();
        app.update();
        assert!(described_by(&app, first).is_empty());

        app.world_mut()
            .entity_mut(tooltip)
            .insert(PopoverAnchor::Entity(second));
        app.update();
        app.world_mut().entity_mut(tooltip).despawn();
        app.update();
        assert!(described_by(&app, second).is_empty());
    }

    #[test]
    fn tooltip_is_not_clipped_by_its_container() {
        let mut app = app();
        let tooltip = app.world_mut().spawn(TooltipPopup::default()).id();
        assert!(app.world().entity(tooltip).contains::<OverrideClip>());
    }
}
