//! Binds feathers buttons to editor actions with `RunAction`.
//!
//! "Add 5" raises the count. "Reset" is only available while the count is above zero, so its
//! button disables itself after a reset and enables again after the next add.

use bevy::{
    editor_actions::prelude::*,
    feathers::{
        controls::FeathersButton,
        dark_theme::create_dark_theme,
        display::caption,
        theme::{ThemeBackgroundColor, UiTheme},
        tokens, FeathersPlugins,
    },
    prelude::*,
};

#[derive(Resource, Default)]
struct Count(i64);

#[derive(Component, Default, Clone)]
struct CountText;

struct Add;

impl EditorAction for Add {
    const ID: &'static str = "counter.add";
    const LABEL: &'static str = "Add 5";
    const PARAMETERS: &'static [ActionParam] =
        &[ActionParam::new("amount", ActionValueKind::Int, "How much to add").required()];

    fn run() -> impl ActionSystem {
        action_system(|In(args): In<ActionArgs>, mut count: ResMut<Count>| {
            count.0 += args.get_i64("amount").unwrap_or_default();
            ActionResult::Finished
        })
    }
}

struct Reset;

impl EditorAction for Reset {
    const ID: &'static str = "counter.reset";
    const LABEL: &'static str = "Reset";

    fn run() -> impl ActionSystem {
        action_system(|In(_): In<ActionArgs>, mut count: ResMut<Count>| {
            count.0 = 0;
            ActionResult::Finished
        })
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|count: Res<Count>| count.0 > 0)
    }
}

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, FeathersPlugins, EditorActionsPlugin))
        .insert_resource(UiTheme(create_dark_theme()))
        .init_resource::<Count>()
        .register_editor_action::<Add>()
        .register_editor_action::<Reset>()
        .add_systems(Startup, scene.spawn())
        .add_systems(Update, update_count_text.run_if(resource_changed::<Count>))
        .run();
}

fn scene() -> impl SceneList {
    let add = RunAction::new::<Add>().with_args(ActionArgs::new().with("amount", 5));
    let reset = RunAction::new::<Reset>();
    bsn_list! {
        Camera2d
        --
        Node {
            width: percent(100),
            height: percent(100),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            column_gap: px(10),
        }
        ThemeBackgroundColor(tokens::WINDOW_BG)
        Children [
            @FeathersButton add Children [ @caption(Add::LABEL) ]
            --
            @caption("0") CountText
            --
            @FeathersButton reset Children [ @caption(Reset::LABEL) ]
        ]
    }
}

fn update_count_text(count: Res<Count>, mut text: Single<&mut Text, With<CountText>>) {
    text.0 = count.0.to_string();
}
