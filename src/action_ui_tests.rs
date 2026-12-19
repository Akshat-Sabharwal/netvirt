use super::*;
use crate::{actions::Action, model};
use ratatui::{backend::TestBackend, Terminal};

#[test]
fn every_catalog_entry_has_a_unique_reachable_wizard_path() {
    let snapshot = model::demo();
    let scope = &snapshot.scopes[0];
    let mut seen = Vec::new();
    for verb in Verb::ALL {
        for (resource_index, resource) in resources(verb).iter().enumerate() {
            for (operation_index, entry) in operations(verb, *resource).iter().enumerate() {
                assert!(!entry.help.is_empty());
                assert!(
                    !seen.contains(&entry.action),
                    "{:?} appears twice",
                    entry.action
                );
                seen.push(entry.action);
                let mut wizard = Wizard::new(verb);
                wizard.cursor = resource_index;
                assert!(matches!(
                    wizard.activate(scope, &snapshot.scopes.iter().collect::<Vec<_>>(), "lo"),
                    Next::Stay
                ));
                wizard.cursor = operation_index;
                assert!(matches!(
                    wizard.activate(scope, &snapshot.scopes.iter().collect::<Vec<_>>(), "lo"),
                    Next::Stay
                ));
                let Stage::Options(form) = wizard.stage else {
                    panic!("expected Options for {:?}", entry.action)
                };
                assert_eq!(form.action, entry.action);
                assert_eq!(form.values.len(), form.fields.len());
                assert!(form
                    .fields
                    .iter()
                    .all(|field| !field.label.is_empty() && !field.help.is_empty()));
            }
        }
    }
    assert_eq!(seen.len(), OPERATIONS.len());
}

#[test]
fn repeated_enter_does_not_submit_a_configured_action() {
    let snapshot = model::demo();
    let scope = &snapshot.scopes[0];
    let mut wizard = Wizard::new(Verb::Set);
    wizard.stage = Stage::Options(Form::new(Action::LinkState, scope, "lo"));
    for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
        let event = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, kind);
        assert!(matches!(
            wizard.key(event, &HitAreas::default(), scope, &snapshot.scopes, "lo"),
            Next::Stay
        ));
    }
    let event = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let Next::Run(arguments) =
        wizard.key(event, &HitAreas::default(), scope, &snapshot.scopes, "lo")
    else {
        panic!("expected Run")
    };
    assert_eq!(arguments, ["ip", "link", "set", "dev", "lo", "up"]);
}

#[test]
fn a_focused_host_can_create_a_port_connected_to_another_namespace() {
    let snapshot = model::demo();
    let host = &snapshot.scopes[2];
    let mut wizard =
        Wizard::new(Verb::Create).scoped(crate::CanvasFocus::Host(host.name.clone()), false);
    wizard.stage = Stage::Options(Form::new(Action::CreateVeth, host, ""));
    let Stage::Options(form) = &mut wizard.stage else {
        unreachable!()
    };
    form.values[3] = "blue".into();
    let Next::Run(args) = wizard.key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &HitAreas::default(),
        host,
        &snapshot.scopes,
        "",
    ) else {
        panic!("Expected a veth command")
    };
    assert_eq!(
        args,
        [
            "ip", "link", "add", "name", "eth0", "netns", "orange", "type", "veth", "peer", "name",
            "veth-b", "netns", "blue"
        ]
    );
}

#[test]
fn toggles_have_no_text_input_and_cycle_in_both_directions() {
    let snapshot = model::demo();
    let scope = &snapshot.scopes[0];
    let mut form = Form::new(Action::LinkState, scope, "lo");
    form.field = 1;
    assert!(form.text_input().is_none());
    let mut wizard = Wizard::new(Verb::Set);
    wizard.stage = Stage::Options(form);
    let hits = HitAreas::default();
    for (key, expected) in [
        (KeyCode::Right, "down"),
        (KeyCode::Right, "up"),
        (KeyCode::Left, "down"),
    ] {
        let event = KeyEvent::new(key, KeyModifiers::NONE);
        assert!(matches!(
            wizard.key(event, &hits, scope, &snapshot.scopes, "lo"),
            Next::Stay
        ));
        let Stage::Options(ref form) = wizard.stage else {
            panic!("expected Options")
        };
        assert_eq!(form.values[1], expected);
    }
}

#[test]
fn back_navigation_reselects_the_operation_and_resource() {
    let mut wizard = Wizard::new(Verb::Create);
    let snapshot = model::demo();
    wizard.stage = Stage::Options(Form::new(Action::CreateVlan, &snapshot.scopes[0], "lo"));
    assert!(matches!(wizard.back(), Next::Stay));
    let Stage::Operations(verb, resource) = wizard.stage else {
        panic!("expected Operations")
    };
    assert_eq!(
        operations(verb, resource)[wizard.cursor].action,
        Action::CreateVlan
    );
    assert!(matches!(wizard.back(), Next::Stay));
    let Stage::Resources(verb) = wizard.stage else {
        panic!("expected Resources")
    };
    assert_eq!(resources(verb)[wizard.cursor], resource);
    assert_eq!(verb, Verb::Create);
    assert!(matches!(wizard.back(), Next::Close));
}

#[test]
fn a_mouse_namespace_picker_updates_the_exact_veth_preview() {
    let snapshot = model::demo();
    let scope = &snapshot.scopes[0];
    let mut form = Form::new(Action::CreateVeth, scope, "");
    form.field = 3;
    let mut wizard = Wizard::new(Verb::Create);
    wizard.stage = Stage::Options(form);
    let mut term = Terminal::new(TestBackend::new(96, 30)).unwrap();
    let mut hits = HitAreas::default();
    term.draw(|frame| hits = render(frame, frame.area(), &wizard, scope, &snapshot.scopes, false))
        .unwrap();
    let (area, _) = hits
        .choices
        .iter()
        .find(|(_, value)| value == "orange")
        .unwrap();
    assert!(matches!(
        wizard.mouse(
            (Position::new(area.x, area.y), true, 0),
            &hits,
            scope,
            &snapshot.scopes,
            ""
        ),
        Next::Stay
    ));
    let Stage::Options(form) = wizard.stage else {
        panic!("expected Options")
    };
    assert_eq!(
        form.preview(scope, &snapshot.scopes),
        (
            "ip link add name veth-a type veth peer name veth-b netns orange".into(),
            None
        )
    );
}

#[test]
fn grids_render_and_keep_visible_buttons_inside_the_terminal_at_multiple_sizes() {
    let snapshot = model::demo();
    let wizard = Wizard::new(Verb::Remove);
    for (width, height) in [(36, 13), (60, 20), (100, 26), (144, 42)] {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut hits = HitAreas::default();
        term.draw(|frame| {
            hits = render(
                frame,
                frame.area(),
                &wizard,
                &snapshot.scopes[0],
                &snapshot.scopes,
                true,
            )
        })
        .unwrap();
        assert!(!hits.rows.is_empty());
        assert!(hits
            .rows
            .iter()
            .all(|(rect, _)| rect.right() <= width && rect.bottom() <= height));
        assert!(hits.back.right() <= width && hits.back.bottom() <= height);
        assert!(hits.output.right() <= width && hits.output.bottom() <= height);
    }
}

#[test]
fn roomy_action_forms_space_fields_help_controls_and_preview() {
    let snapshot = model::demo();
    let scope = &snapshot.scopes[0];
    let mut wizard = Wizard::new(Verb::Create);
    let mut form = Form::new(Action::CreateNamespace, scope, "");
    form.values[0] = "lab".into();
    wizard.stage = Stage::Options(form);
    let mut term = Terminal::new(TestBackend::new(120, 48)).unwrap();
    let mut hits = HitAreas::default();
    term.draw(|frame| hits = render(frame, frame.area(), &wizard, scope, &snapshot.scopes, false))
        .unwrap();
    let field = hits.rows[0].0;
    let buffer = term.backend().buffer();
    assert_eq!(buffer[(field.x - 4, field.y)].symbol(), "│");
    assert_eq!(buffer[(field.x - 3, field.y)].symbol(), " ");
    assert_eq!(buffer[(field.x - 2, field.y)].symbol(), " ");
    assert_eq!(buffer[(field.x - 1, field.y)].symbol(), " ");
    assert_eq!(hits.run.x, hits.back.right() + 2);
    assert_eq!(hits.choices.len(), 5);
    assert!(hits.choices.windows(2).all(|entries| {
        let (first, second) = (entries[0].0, entries[1].0);
        first.x == second.x && first.y + 1 == second.y
    }));
    assert!(hits.back.y > hits.choices.last().unwrap().0.bottom());
    let bottom = (hits.back.y + 1..hits.back.y + 4)
        .find(|y| buffer[(field.x - 4, *y)].symbol() == "╰")
        .unwrap();
    assert_eq!(buffer[(field.x - 4, bottom + 1)].symbol(), " ");
    assert_eq!(buffer[(field.x - 4, bottom + 2)].symbol(), "╭");
}

#[test]
fn partial_interface_and_namespace_values_complete_with_tab() {
    let snapshot = model::demo();
    let scope = &snapshot.scopes[0];
    let mut form = Form::new(Action::CreateVeth, scope, "");
    form.field = 1;
    let mut wizard = Wizard::new(Verb::Create);
    wizard.stage = Stage::Options(form);
    for key in [
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
    ] {
        wizard.key(key, &HitAreas::default(), scope, &snapshot.scopes, "");
    }
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    wizard.key(tab, &HitAreas::default(), scope, &snapshot.scopes, "");
    let Stage::Options(form) = &wizard.stage else {
        panic!("expected form")
    };
    assert_eq!(form.values[1], "orange");
    assert_eq!(form.field, 1);
    wizard.key(tab, &HitAreas::default(), scope, &snapshot.scopes, "");
    let Stage::Options(form) = &wizard.stage else {
        panic!("expected form")
    };
    assert_eq!(form.field, 1);
    assert_ne!(form.values[1], "orange");
    wizard.key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &HitAreas::default(),
        scope,
        &snapshot.scopes,
        "",
    );
    let Stage::Options(form) = &wizard.stage else {
        panic!("expected form")
    };
    assert_eq!(form.field, 2);

    let mut form = Form::new(Action::AddAddress, scope, "");
    form.field = 1;
    form.values[1] = "br-l".into();
    let choices = form_suggestions(&form, scope, &[scope], false);
    assert_eq!(choices[0].value, "br-lab");
}

#[test]
fn tabs_wrap_suggestions_without_moving_between_form_fields() {
    let snapshot = model::demo();
    let scope = &snapshot.scopes[0];
    let mut form = Form::new(Action::CreateVeth, scope, "");
    form.field = 1;
    let mut wizard = Wizard::new(Verb::Create);
    wizard.stage = Stage::Options(form);
    for (key, expected) in [
        (KeyCode::Tab, "blue"),
        (KeyCode::BackTab, "current"),
        (KeyCode::BackTab, "orange"),
        (KeyCode::Tab, "current"),
    ] {
        wizard.key(
            KeyEvent::from(key),
            &HitAreas::default(),
            scope,
            &snapshot.scopes,
            "",
        );
        let Stage::Options(form) = &wizard.stage else {
            panic!("expected form")
        };
        assert_eq!(form.field, 1);
        assert_eq!(form.values[1], expected);
    }
    wizard.key(
        KeyEvent::from(KeyCode::Down),
        &HitAreas::default(),
        scope,
        &snapshot.scopes,
        "",
    );
    let Stage::Options(form) = &wizard.stage else {
        panic!("expected form")
    };
    assert_eq!(form.field, 2);
}
