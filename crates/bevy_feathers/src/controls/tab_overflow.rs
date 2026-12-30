use bevy_app::{Plugin, PostUpdate};
use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::Entity,
    hierarchy::Children,
    query::{With, Without},
    reflect::ReflectComponent,
    schedule::{common_conditions::any_with_component, IntoScheduleConfigs},
    system::{Query, Res},
};
use bevy_input_focus::InputFocus;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_ui::{ComputedNode, Node, PositionType, UiSystems, Val};
use bevy_ui_widgets::SelectedTab;

use super::{FeathersTab, FeathersTabList, FeathersTabListStartAdornment, TabCaption};

/// Hides the tabs of a horizontal [`FeathersTabList`] that do not fit, so that the others keep their
/// full width.
///
/// The selected and the focused tab are always shown. The app can list the
/// [`hidden`](Self::hidden) tabs in a menu, which it puts at the end of the list.
#[derive(Component, Debug, Default, Clone, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, PartialEq)]
pub struct FeathersTabOverflow {
    /// The width that is kept free after the tabs, in logical pixels.
    pub reserved: f32,
    /// The width that is also kept free while there are hidden tabs, for the menu with them.
    pub menu_width: f32,
    hidden: Vec<Entity>,
}

impl FeathersTabOverflow {
    /// Keeps `reserved` logical pixels free after the tabs, and `menu_width` more while there are
    /// hidden tabs.
    pub fn new(reserved: f32, menu_width: f32) -> Self {
        Self {
            reserved,
            menu_width,
            hidden: Vec::new(),
        }
    }

    /// The tabs that have no room, in their order in the list.
    pub fn hidden(&self) -> &[Entity] {
        &self.hidden
    }
}

/// Returns which of the tabs with `widths` are shown in `space`, starting with the first. Those for
/// which `is_kept` returns `true` are always shown.
fn tabs_that_fit(
    widths: &[f32],
    is_kept: impl Fn(usize) -> bool,
    gap: f32,
    space: f32,
) -> Vec<bool> {
    const ROUNDING: f32 = 0.5;
    let kept = widths
        .iter()
        .enumerate()
        .filter(|(index, _)| is_kept(*index));
    let mut free = space + gap + ROUNDING - kept.map(|(_, width)| width + gap).sum::<f32>();
    let mut is_full = false;
    widths
        .iter()
        .enumerate()
        .map(|(index, width)| {
            if is_kept(index) {
                return true;
            }
            is_full |= width + gap > free;
            if !is_full {
                free -= width + gap;
            }
            !is_full
        })
        .collect()
}

fn pixels(value: Val) -> f32 {
    match value {
        Val::Px(pixels) => pixels,
        _ => 0.0,
    }
}

fn hide_tabs_without_room(
    mut lists: Query<
        (
            &Node,
            &ComputedNode,
            &Children,
            &SelectedTab,
            &mut FeathersTabOverflow,
        ),
        (With<FeathersTabList>, Without<FeathersTab>),
    >,
    starts: Query<
        (&Node, &ComputedNode),
        (With<FeathersTabListStartAdornment>, Without<FeathersTab>),
    >,
    mut tabs: Query<(&ComputedNode, &Children, &mut Node, &mut Visibility), With<FeathersTab>>,
    captions: Query<&ComputedNode, With<TabCaption>>,
    focus: Option<Res<InputFocus>>,
) {
    let focused = focus.and_then(|focus| focus.get());
    for (list, computed, children, selected, mut overflow) in &mut lists {
        if computed.is_empty() {
            continue;
        }
        let scale = computed.inverse_scale_factor;
        let gap = pixels(list.column_gap);
        let inset = computed.content_inset();
        let mut space = (computed.size().x - inset.min_inset.x - inset.max_inset.x) * scale;
        let mut listed = Vec::new();
        let mut widths = Vec::new();
        for child in children {
            if let Ok((node, start)) = starts.get(*child) {
                let margin = pixels(node.margin.left) + pixels(node.margin.right);
                space -= start.size().x * scale + margin + gap;
            }
            let Ok((tab, parts, ..)) = tabs.get(*child) else {
                continue;
            };
            let caption = parts.iter().find_map(|part| captions.get(*part).ok());
            let clipped = caption.map_or(0.0, |caption| {
                (caption.content_size().x - caption.size().x).max(0.0)
            });
            listed.push(*child);
            widths.push((tab.size().x + clipped) * scale);
        }

        let is_kept = |index: usize| {
            let tab = Some(listed[index]);
            tab == selected.0 || tab == focused
        };
        space -= overflow.reserved;
        let mut shown = tabs_that_fit(&widths, is_kept, gap, space);
        if shown.contains(&false) {
            shown = tabs_that_fit(&widths, is_kept, gap, space - overflow.menu_width);
        }
        let is_alone = shown.iter().filter(|shown| **shown).count() == 1;
        let mut hidden = Vec::new();
        for (tab, shown) in listed.iter().zip(shown) {
            let Ok((.., mut node, mut visibility)) = tabs.get_mut(*tab) else {
                continue;
            };
            let (position, wanted, shrink) = match shown {
                true if is_alone => (PositionType::Relative, Visibility::Inherited, 1.0),
                true => (PositionType::Relative, Visibility::Inherited, 0.0),
                false => (PositionType::Absolute, Visibility::Hidden, 0.0),
            };
            if node.position_type != position || node.flex_shrink != shrink {
                node.position_type = position;
                node.flex_shrink = shrink;
            }
            visibility.set_if_neq(wanted);
            if !shown {
                hidden.push(*tab);
            }
        }
        if overflow.hidden != hidden {
            overflow.hidden = hidden;
        }
    }
}

/// Plugin which hides the tabs that do not fit in lists with a [`FeathersTabOverflow`].
pub struct TabOverflowPlugin;

impl Plugin for TabOverflowPlugin {
    fn build(&self, app: &mut bevy_app::App) {
        app.add_systems(
            PostUpdate,
            hide_tabs_without_room
                .run_if(any_with_component::<FeathersTabOverflow>)
                .before(UiSystems::Prepare),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::App;
    use bevy_ecs::hierarchy::ChildOf;
    use bevy_math::Vec2;
    use bevy_ui::px;

    #[test]
    fn the_first_tabs_and_the_kept_one_are_shown() {
        let fit = |kept: usize, space| {
            tabs_that_fit(&[40.0, 60.0, 50.0, 20.0], |index| index == kept, 5.0, space)
        };
        assert_eq!(fit(0, 185.0), [true; 4]);
        assert_eq!(fit(0, 184.0), [true, true, true, false]);
        assert_eq!(fit(3, 130.0), [true, true, false, true]);
        assert_eq!(fit(2, 96.0), [true, false, true, false]);
        assert_eq!(fit(2, 10.0), [false, false, true, false]);
    }

    fn computed(width: f32, content: f32) -> ComputedNode {
        ComputedNode {
            size: Vec2::new(width, 30.0),
            content_size: Vec2::new(content, 30.0),
            ..Default::default()
        }
    }

    #[test]
    fn tabs_without_room_are_hidden_and_shown_again() {
        let mut app = App::new();
        app.add_plugins(TabOverflowPlugin);
        let world = app.world_mut();
        let list = world
            .spawn((
                FeathersTabList,
                Node {
                    column_gap: px(5),
                    ..Default::default()
                },
                computed(200.0, 200.0),
                FeathersTabOverflow::new(20.0, 30.0),
            ))
            .id();
        let tabs = [40.0, 60.0, 80.0].map(|width| {
            let tab = world
                .spawn((
                    FeathersTab,
                    Node::default(),
                    computed(width, width),
                    ChildOf(list),
                ))
                .id();
            world.spawn((
                TabCaption,
                Node::default(),
                computed(width - 16.0, width - 16.0),
                ChildOf(tab),
            ));
            tab
        });
        world.entity_mut(list).insert(SelectedTab(Some(tabs[2])));
        app.update();
        let hidden = |app: &App| {
            let overflow = app.world().get::<FeathersTabOverflow>(list).unwrap();
            overflow.hidden().to_vec()
        };
        assert_eq!(hidden(&app), [tabs[1]]);
        let is_hidden =
            |app: &App, tab| app.world().get::<Visibility>(tab) == Some(&Visibility::Hidden);
        assert!(is_hidden(&app, tabs[1]));
        assert!(!is_hidden(&app, tabs[2]));

        app.world_mut()
            .entity_mut(list)
            .insert(computed(210.0, 210.0));
        app.update();
        assert!(hidden(&app).is_empty());
        assert!(!is_hidden(&app, tabs[1]));
    }
}
