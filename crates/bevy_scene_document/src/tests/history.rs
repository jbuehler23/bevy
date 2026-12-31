use super::*;

type Done = Result<(), String>;

impl Fixture {
    pub(super) fn step(&mut self, label: &str, change: impl FnOnce(&mut World, Entity)) {
        let root = self.root();
        edit_scene(self.world(), root, SceneEdit::new(label), |world| {
            change(world, root);
            Done::Ok(())
        })
        .unwrap();
    }

    fn root(&mut self) -> Entity {
        let world = self.app.world_mut();
        world
            .query_filtered::<Entity, With<SceneDocument>>()
            .single(world)
            .unwrap()
    }

    pub(super) fn undo(&mut self) -> Option<SceneTravel> {
        let root = self.root();
        undo_scene_edit(self.world(), root)
    }

    pub(super) fn redo(&mut self) -> Option<SceneTravel> {
        let root = self.root();
        redo_scene_edit(self.world(), root)
    }

    fn history(&mut self) -> &SceneHistory {
        let root = self.root();
        self.app.world().get::<SceneHistory>(root).unwrap()
    }

    fn labels(&mut self) -> (Vec<String>, usize) {
        let (labels, done) = self.history().steps();
        (labels.map(ToString::to_string).collect(), done)
    }

    fn set_health(&mut self, edit: SceneEdit, health: f32) {
        let root = self.root();
        edit_scene(self.world(), root, edit, |world| {
            edit_component(world, root, TypeId::of::<Stats>(), |value| {
                value.downcast_mut::<Stats>().unwrap().health = health;
            })
        })
        .unwrap();
    }
}

fn rename(world: &mut World, entity: Entity, name: &str) {
    rename_scene_entity(world, entity, name).unwrap();
}

#[test]
fn a_step_is_undone_and_redone() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    fixture.set_health(SceneEdit::new("Edit Stats"), 0.75);
    let edited = fixture.text(root);
    assert_eq!(edited, SCENE.replace("health: 0.5", "health: 0.75"));
    assert_eq!(fixture.history().undo_label(), Some("Edit Stats"));
    assert_eq!(fixture.history().redo_label(), None);

    let undone = fixture.undo().unwrap();
    assert_eq!(undone.label, "Edit Stats");
    assert_eq!(undone.changed, [root]);
    assert_eq!(fixture.text(root), SCENE);
    assert_eq!(fixture.history().redo_label(), Some("Edit Stats"));
    assert_eq!(fixture.undo(), None);

    assert!(fixture.redo().is_some());
    assert_eq!(fixture.text(root), edited);
    assert_eq!(fixture.redo(), None);
}

#[test]
fn a_step_is_done_until_it_is_undone() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    assert_eq!(fixture.history().last_step(), None);
    fixture.set_health(SceneEdit::new("First"), 0.75);
    let first = fixture.history().last_step().unwrap();
    fixture.set_health(SceneEdit::new("Second"), 0.8);
    let second = fixture.history().last_step().unwrap();
    let is_done =
        |fixture: &mut Fixture| [first, second].map(|step| fixture.history().is_done(step));
    assert_eq!(is_done(&mut fixture), [true, true]);
    fixture.undo().unwrap();
    assert_eq!(is_done(&mut fixture), [true, false]);
    fixture.redo().unwrap();
    assert_eq!(is_done(&mut fixture), [true, true]);
    fixture.undo().unwrap();
    fixture.set_health(SceneEdit::new("Third"), 0.9);
    assert_eq!(is_done(&mut fixture), [true, false]);
}

#[test]
fn a_deleted_entity_comes_back_with_everything_in_it() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let (gate, well) = (fixture.scene("Gate"), fixture.scene("Well"));
    fixture.step("Rename Well", |world, _| rename(world, well, "Spring"));
    let renamed = fixture.text(root);
    fixture.step("Delete Gate", |world, _| {
        remove_scene_entity(world, gate).unwrap();
    });
    fixture.step("Delete Spring", |world, _| {
        remove_scene_entity(world, well).unwrap();
    });
    fixture.update();
    let deleted = fixture.text(root);
    assert!(!deleted.contains("Children"), "{deleted}");
    assert_eq!(fixture.count::<PreviewOf>(), 1);

    fixture.undo().unwrap();
    let back = fixture.undo().unwrap();
    assert!(back.changed.contains(&gate));
    fixture.update();
    assert_eq!(fixture.text(root), renamed);
    assert_eq!(fixture.children("Village"), ["Gate", "Spring"]);
    assert_eq!(fixture.children("Spring"), ["Bucket"]);
    assert_eq!(fixture.get::<Pair>("Gate"), Some(Pair(1, 2.0)));

    fixture.undo().unwrap();
    assert_eq!(fixture.text(root), SCENE);
    for _ in 0..3 {
        fixture.redo().unwrap();
    }
    assert_eq!(fixture.text(root), deleted);
}

#[test]
fn a_despawned_entity_can_be_brought_back() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let well = fixture.scene("Well");
    fixture.step("Rename Well", |world, _| rename(world, well, "Spring"));
    fixture.step("Delete Spring", |world, _| {
        world.despawn(well);
    });
    let deleted = fixture.text(root);
    fixture.undo().unwrap();
    fixture.undo().unwrap();
    fixture.update();
    assert_eq!(fixture.text(root), SCENE);
    assert_ne!(fixture.scene("Well"), well);
    fixture.redo().unwrap();
    fixture.redo().unwrap();
    assert_eq!(fixture.text(root), deleted);
}

#[test]
fn a_gesture_is_one_step() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let drag = SceneEdit::new("Drag").in_gesture(root, "health");
    for frame in 1..=50 {
        fixture.set_health(drag.clone(), frame as f32);
    }
    assert_eq!(fixture.labels(), (vec!["Drag".into()], 1));
    end_scene_gesture(fixture.world(), root);
    fixture.set_health(drag.clone(), 60.0);
    assert_eq!(fixture.labels().1, 2);
    fixture.undo().unwrap();
    assert!(fixture.text(root).contains("health: 50"));
    fixture.set_health(drag.clone(), 70.0);
    assert_eq!(fixture.labels().1, 2);
    fixture.undo().unwrap();
    fixture.undo().unwrap();
    assert_eq!(fixture.text(root), SCENE);

    fixture.set_health(drag.clone(), 1.0);
    fixture.set_health(drag, 0.5);
    assert_eq!(fixture.labels(), (vec![], 0));
}

#[test]
fn a_gesture_can_be_taken_back_while_it_goes_on() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let drag = SceneEdit::new("Drag").in_gesture(root, "health");
    assert!(!restore_scene_gesture(fixture.world(), root, "health"));
    fixture.set_health(drag.clone(), 5.0);
    fixture.set_health(drag.clone(), 6.0);
    assert!(!restore_scene_gesture(fixture.world(), root, "other"));
    assert!(restore_scene_gesture(fixture.world(), root, "health"));
    assert_eq!(fixture.text(root), SCENE);
    assert_eq!(fixture.labels(), (vec![], 0));
    assert!(!fixture.history().is_unsaved());

    fixture.set_health(drag.clone(), 7.0);
    assert_eq!(fixture.labels(), (vec!["Drag".into()], 1));
    let well = fixture.scene("Well");
    fixture.step("Rename Well", |world, _| rename(world, well, "Spring"));
    assert!(!restore_scene_gesture(fixture.world(), root, "health"));
    assert_eq!(fixture.labels().1, 2);
}

#[test]
fn a_new_edit_drops_what_was_undone() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    let before = fixture.count::<SceneNode>();
    fixture.step("Add", |world, root| {
        let new = spawn_scene_text(world, "#New Children [ #Inner ]").unwrap();
        let place = ScenePlace {
            parent: root,
            list: 0,
            index: 0,
        };
        move_scene_entity(world, new, place).unwrap();
    });
    assert_eq!(fixture.count::<SceneNode>(), before + 2);
    fixture.undo().unwrap();
    fixture.set_health(SceneEdit::new("Edit Stats"), 2.0);
    assert_eq!(fixture.labels(), (vec!["Edit Stats".into()], 1));
    assert_eq!(fixture.redo(), None);
    assert_eq!(fixture.count::<SceneNode>(), before);
}

#[test]
fn a_failed_edit_leaves_nothing_behind() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let well = fixture.scene("Well");
    let nodes = fixture.count::<SceneNode>();
    let failed = edit_scene(fixture.world(), root, SceneEdit::new("Break"), |world| {
        rename(world, well, "Spring");
        duplicate_scene_entity(world, well).unwrap();
        world.despawn(well);
        Done::Err("broken".into())
    });
    assert_eq!(failed, Err("broken".into()));
    assert_eq!(fixture.text(root), SCENE);
    assert_eq!(fixture.labels(), (vec![], 0));
    assert_eq!(fixture.count::<SceneNode>(), nodes);
    assert!(!fixture.history().is_unsaved());
}

#[test]
fn an_edit_inside_of_another_is_part_of_it() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let well = fixture.scene("Well");
    fixture.step("Outer", |world, root| {
        rename(world, root, "Town");
        let inner = SceneEdit::new("Inner");
        let kept = edit_scene(world, root, inner.clone(), |world| {
            rename(world, well, "Spring");
            Done::Ok(())
        });
        assert!(kept.is_ok());
        let failed = edit_scene(world, root, inner, |world| {
            rename(world, well, "Lake");
            Done::Err("broken".into())
        });
        assert!(failed.is_err());
        assert_eq!(undo_scene_edit(world, root), None);
    });
    let changed = SCENE.replace("Village", "Town").replace("Well", "Spring");
    assert_eq!(fixture.text(root), changed);
    assert_eq!(fixture.labels(), (vec!["Outer".into()], 1));
    fixture.undo().unwrap();
    assert_eq!(fixture.text(root), SCENE);
}

#[test]
fn a_change_without_a_step_is_not_lost() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let well = fixture.scene("Well");
    fixture.set_health(SceneEdit::new("Edit Stats"), 2.0);
    rename(fixture.world(), well, "Spring");
    fixture.set_health(SceneEdit::new("Edit Stats"), 3.0);
    assert_eq!(fixture.labels().1, 3);
    fixture.undo().unwrap();
    assert!(fixture.text(root).contains("#Spring"));
    fixture.undo().unwrap();
    assert!(fixture.text(root).contains("#Well"));
    fixture.undo().unwrap();
    assert_eq!(fixture.text(root), SCENE);
}

#[test]
fn undoing_to_the_saved_scene_is_not_unsaved() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    assert!(!fixture.history().is_unsaved());
    let typing = SceneEdit::new("Type").in_gesture(root, "health");
    fixture.set_health(typing.clone(), 2.0);
    assert!(fixture.history().is_unsaved());
    mark_scene_saved(fixture.world(), root);
    assert!(!fixture.history().is_unsaved());
    fixture.set_health(typing, 3.0);
    assert!(fixture.history().is_unsaved());
    fixture.undo().unwrap();
    assert!(!fixture.history().is_unsaved());
    fixture.undo().unwrap();
    assert!(fixture.history().is_unsaved());
    fixture.set_health(SceneEdit::new("Edit Stats"), 4.0);
    fixture.undo().unwrap();
    assert!(fixture.history().is_unsaved());
}

#[test]
fn only_the_preview_of_what_changed_is_updated() {
    let mut fixture = Fixture::new(&[]);
    fixture.open(SCENE);
    let before = fixture.snapshot();
    let bucket = fixture.scene("Bucket");
    fixture.step("Delete Bucket", |world, _| {
        remove_scene_entity(world, bucket).unwrap();
    });
    fixture.update();
    fixture.undo().unwrap();
    fixture.update();
    let after = fixture.snapshot();
    let others = |all: &[(String, Entity, u32)]| {
        let others = all.iter().filter(|(name, ..)| name != "Bucket");
        others.cloned().collect::<Vec<_>>()
    };
    assert_eq!(others(&before), others(&after));
    assert_eq!(fixture.children("Well"), ["Bucket"]);
}

#[test]
fn a_step_keeps_the_selection() {
    #[derive(Resource)]
    struct Selected(Vec<Entity>);
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let well = fixture.scene("Well");
    let selection = |world: &World| world.resource::<Selected>().0.clone();
    fixture.world().insert_resource(SceneSelection(selection));
    fixture.world().insert_resource(Selected(vec![well]));
    fixture.step("Delete Well", |world, _| {
        remove_scene_entity(world, well).unwrap();
        world.resource_mut::<Selected>().0 = vec![root];
    });
    assert_eq!(fixture.undo().unwrap().selected, Some(vec![well]));
    assert_eq!(fixture.redo().unwrap().selected, Some(vec![root]));
}

#[test]
fn closing_a_scene_despawns_what_was_deleted() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let well = fixture.scene("Well");
    fixture.step("Delete Well", |world, _| {
        remove_scene_entity(world, well).unwrap();
    });
    assert_eq!(fixture.count::<SceneNode>(), 4);
    fixture.world().despawn(root);
    fixture.update();
    assert_eq!(fixture.count::<SceneNode>(), 0);
}

#[test]
fn copies_of_several_entities_are_placed_behind_the_last_one() {
    let mut fixture = Fixture::new(&[]);
    let text = |names: &[&str]| {
        let names = names.join("\n    --\n    #");
        format!("Children [\n    #{names}\n]\n")
    };
    let root = fixture.open(&text(&["Door", "Door3", "Well", "Bridge"]));
    let entities = ["Door", "Well"].map(|name| fixture.scene(name));
    let copies = duplicate_scene_entities(fixture.world(), &entities).unwrap();
    let expected = ["Door", "Door3", "Well", "Door2", "Well2", "Bridge"];
    assert_eq!(fixture.text(root), text(&expected));
    assert_eq!(copies, ["Door2", "Well2"].map(|name| fixture.scene(name)));
    duplicate_scene_entities(fixture.world(), &entities[..1]).unwrap();
    assert!(fixture.text(root).contains("#Door4"));
}

#[test]
fn copies_keep_comments_and_unknown_types_and_get_a_free_name() {
    let mut fixture = Fixture::new(&[]);
    let text = "#Shop
Children [
    // Mind the step.
    #Door
    // Not known here.
    game::Hinge { side: \"left\" }
    Children [
        #Knob
    ]
    --
    #Door2
]
";
    let root = fixture.open(text);
    let door = fixture.scene("Door");
    let copy = duplicate_scene_entity(fixture.world(), door).unwrap();
    let part = &text[text.find("    // Mind").unwrap()..text.find("    --").unwrap()];
    let copied = part.replace("#Door", "#Door3");
    let expected = text.replace(part, &format!("{part}    --\n{copied}"));
    assert_eq!(fixture.text(root), expected);

    let place = ScenePlace {
        parent: copy,
        list: 0,
        index: 1,
    };
    let copied = fixture.text(door);
    let pasted = paste_scene_text(fixture.world(), &copied, place).unwrap();
    let node = fixture.world().get::<SceneNode>(pasted).unwrap();
    assert_eq!(node.name(), Some("Door4"));
    assert_eq!(fixture.text(pasted), copied.replace("#Door", "#Door4"));
    assert_eq!(duplicate_scene_entity(fixture.world(), root), None);
    assert_eq!(
        duplicate_scene_entities(fixture.world(), &[door, root]),
        None
    );
    let nodes = fixture.count::<SceneNode>();
    assert!(matches!(
        paste_scene_text(fixture.world(), "no {", place),
        Err(PasteError::NotAScene(_))
    ));
    let missing = ScenePlace { list: 9, ..place };
    assert!(paste_scene_text(fixture.world(), "#A", missing).is_err());
    assert_eq!(fixture.count::<SceneNode>(), nodes);
}

#[test]
fn a_problem_of_a_pasted_entity_has_no_line_in_the_file() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open("#Shop Children [ #Door ]");
    let door = fixture.scene("Door");
    let place = scene_place(fixture.world(), door).unwrap();
    let text = "#Lamp game::Glow Transform { translation: 1 }";
    let lamp = paste_scene_text(fixture.world(), text, place).unwrap();
    fixture.update();
    let problems = fixture.world().get::<SceneProblems>(lamp).unwrap();
    assert!(!problems.0.is_empty());
    assert!(problems.0.iter().all(|problem| problem.location.is_none()));
    assert!(fixture.world().get::<SceneProblems>(root).is_none());
}

#[test]
fn gestures_that_go_on_at_the_same_time_are_one_step_each() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let gate = fixture.scene("Gate");
    let before = fixture.text(root);
    for number in 0..20 {
        fixture.set_health(
            SceneEdit::new("Health").in_gesture(root, "health"),
            number as f32,
        );
        let edit = SceneEdit::new("Pair").in_gesture(gate, "pair");
        edit_scene(fixture.world(), gate, edit, |world| {
            edit_component(world, gate, TypeId::of::<Pair>(), |value| {
                value.downcast_mut::<Pair>().unwrap().0 = number + 10;
            })
        })
        .unwrap();
    }
    let after = fixture.text(root);
    assert_eq!(fixture.labels(), (vec!["Health".into(), "Pair".into()], 2));
    fixture.undo().unwrap();
    fixture.undo().unwrap();
    assert_eq!(fixture.text(root), before);
    fixture.redo().unwrap();
    fixture.redo().unwrap();
    assert_eq!(fixture.text(root), after);
}

#[test]
fn a_change_without_a_step_is_unsaved() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    assert!(!fixture.history().is_unsaved());
    let mut node = fixture.world().get_mut::<SceneNode>(root).unwrap();
    node.entries.remove(1);
    fixture.app.update();
    assert!(fixture.history().is_unsaved());
    fixture.undo().unwrap();
    assert!(!fixture.history().is_unsaved());

    let well = fixture.scene("Well");
    let bucket = fixture.scene("Bucket");
    detach_scene_entity(fixture.world(), bucket).unwrap();
    fixture.app.update();
    assert!(fixture.history().is_unsaved());
    fixture.undo().unwrap();
    assert_eq!(fixture.text(root), SCENE);
    assert_eq!(
        scene_place(fixture.app.world(), bucket).unwrap().parent,
        well
    );
    fixture.update();
    assert_eq!(fixture.labels().1, 0);
}

#[test]
fn an_entity_added_and_removed_in_one_edit_is_despawned() {
    let mut fixture = Fixture::new(&[]);
    let root = fixture.open(SCENE);
    let count = fixture.count::<SceneNode>();
    let (gate, well) = (fixture.scene("Gate"), fixture.scene("Well"));
    fixture.step("Copy", |world, _| {
        let copy = duplicate_scene_entity(world, well).unwrap();
        remove_scene_entity(world, copy);
    });
    assert_eq!(fixture.count::<SceneNode>(), count);
    assert_eq!(fixture.labels().1, 0);

    fixture.step("Put Away", |world, _| {
        let copy = duplicate_scene_entity(world, well).unwrap();
        let list = children_list(world, copy).unwrap();
        let place = ScenePlace {
            parent: copy,
            list,
            index: 0,
        };
        move_scene_entity(world, gate, place).unwrap();
        remove_scene_entity(world, copy);
    });
    assert_eq!(fixture.count::<SceneNode>(), count);
    fixture.undo().unwrap();
    assert_eq!(fixture.text(root), SCENE);
    assert_eq!(fixture.scene("Gate"), gate);
}

pub(super) struct Dice(pub(super) u64);

impl Dice {
    pub(super) fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }
}

fn nodes_in(world: &World, root: Entity) -> Vec<Entity> {
    let mut found = vec![root];
    let mut next = 0;
    while next < found.len() {
        let children = world.get::<Children>(found[next]);
        found.extend(children.into_iter().flatten().copied());
        next += 1;
    }
    found
}

pub(super) fn random_change(world: &mut World, root: Entity, dice: &mut Dice, number: usize) {
    let nodes = nodes_in(world, root);
    let entity = nodes[dice.roll(nodes.len())];
    match dice.roll(7) {
        0 => rename(world, entity, &format!("Name{number}")),
        1 => {
            remove_scene_entity(world, entity);
        }
        2 if nodes.len() < 60 => {
            duplicate_scene_entity(world, entity);
        }
        3 | 4 => {
            let target = nodes[dice.roll(nodes.len())];
            let list = children_list(world, target).unwrap();
            let place = ScenePlace {
                parent: target,
                list,
                index: dice.roll(4),
            };
            let _ = move_scene_entity(world, entity, place);
        }
        5 => {
            let text = "// Pasted.\ngame::New(1) LikedBy [ #Friend ] Children [ #Baby ]";
            let list = children_list(world, entity).unwrap();
            let place = ScenePlace {
                parent: entity,
                list,
                index: dice.roll(3),
            };
            paste_scene_text(world, text, place).unwrap();
        }
        _ => {
            edit_component(world, entity, TypeId::of::<Pair>(), |value| {
                value.downcast_mut::<Pair>().unwrap().0 = number as u32 + 10;
            })
            .unwrap();
        }
    }
}

#[test]
fn any_sequence_can_be_undone_and_redone() {
    for seed in 1..=12 {
        let mut fixture = Fixture::new(&[]);
        let root = fixture.open(SCENE);
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ seed);
        let mut texts = vec![fixture.text(root)];
        for number in 0..60 {
            let done = fixture.labels().1;
            fixture.step("Change", |world, root| {
                random_change(world, root, &mut dice, number);
            });
            if fixture.labels().1 > done {
                texts.push(fixture.text(root));
            }
            if dice.roll(5) == 0 && fixture.undo().is_some() {
                texts.pop();
                assert_eq!(&fixture.text(root), texts.last().unwrap());
            }
        }
        texts.truncate(fixture.labels().1 + 1);
        for text in texts.iter().rev().skip(1) {
            fixture.undo().unwrap();
            assert_eq!(&fixture.text(root), text);
        }
        assert_eq!(fixture.undo(), None);
        assert_eq!(fixture.text(root), SCENE);
        fixture.update();
        assert_eq!(fixture.children("Village"), ["Gate", "Well"]);
        for text in &texts[1..] {
            fixture.redo().unwrap();
            assert_eq!(&fixture.text(root), text);
        }
        fixture.update();
    }
}
