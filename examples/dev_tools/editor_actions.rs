//! Binds feathers buttons to editor actions with `RunAction`.
//!
//! "Add 5" raises the count. "Reset" is only available while the count is above zero, so its
//! button disables itself after a reset and enables again after the next add. "Take 1" and
//! "Take 10" run the same action with different amounts, and each is only available while the
//! count covers its amount, so the two buttons enable at different counts.
//!
//! Each button gets a tooltip built from its action: the label, the description and, while the
//! button is disabled, the reason the action gives.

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
    const DESCRIPTION: &'static str = "Raises the count";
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
    const DESCRIPTION: &'static str = "Sets the count back to zero";

    fn run() -> impl ActionSystem {
        action_system(|In(_): In<ActionArgs>, mut count: ResMut<Count>| {
            count.0 = 0;
            ActionResult::Finished
        })
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|_: In<ActionArgs>, count: Res<Count>| count.0 > 0)
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|_: In<ActionArgs>| Some("The count is already zero".into()))
    }
}

struct Take;

impl EditorAction for Take {
    const ID: &'static str = "counter.take";
    const LABEL: &'static str = "Take";
    const DESCRIPTION: &'static str = "Lowers the count";
    const PARAMETERS: &'static [ActionParam] =
        &[ActionParam::new("amount", ActionValueKind::Int, "How much to take").required()];

    fn run() -> impl ActionSystem {
        action_system(|In(args): In<ActionArgs>, mut count: ResMut<Count>| {
            count.0 -= args.get_i64("amount").unwrap_or_default();
            ActionResult::Finished
        })
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<ActionArgs>, count: Res<Count>| {
            args.get_i64("amount")
                .is_some_and(|amount| count.0 >= amount)
        })
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(|In(args): In<ActionArgs>| {
            let amount = args.get_i64("amount")?;
            Some(format!("Needs a count of at least {amount}"))
        })
    }
}

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, FeathersPlugins, EditorActionsPlugin))
        .insert_resource(UiTheme(create_dark_theme()))
        .init_resource::<Count>()
        .register_editor_action::<Add>()
        .register_editor_action::<Reset>()
        .register_editor_action::<Take>()
        .add_systems(Startup, scene.spawn())
        .add_systems(Update, update_count_text.run_if(resource_changed::<Count>))
        .run();
}

fn scene() -> impl SceneList {
    let add = RunAction::new::<Add>().with_args(ActionArgs::new().with("amount", 5));
    let reset = RunAction::new::<Reset>();
    let take_one = RunAction::new::<Take>()
        .with_args(ActionArgs::new().with("amount", 1))
        .with_label("Take 1");
    let take_ten = RunAction::new::<Take>()
        .with_args(ActionArgs::new().with("amount", 10))
        .with_label("Take 10");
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
            --
            @FeathersButton take_one Children [ @caption("Take 1") ]
            --
            @FeathersButton take_ten Children [ @caption("Take 10") ]
        ]
    }
}

fn update_count_text(count: Res<Count>, mut text: Single<&mut Text, With<CountText>>) {
    text.0 = count.0.to_string();
}
