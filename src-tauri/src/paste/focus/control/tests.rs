use super::*;

const EDIT: Control<'static> = Control {
    role: UIA_EditControlTypeId,
    class: "Edit",
    id: "",
    has_text: true,
    writable: Some(true),
    offscreen: false,
};

fn unexpected_query() -> FocusCheck<bool> {
    panic!("unexpected UI Automation request")
}

fn identify_editor(control: Control<'_>) -> FocusCheck<FieldKind> {
    control.classify(
        "Chrome_WidgetWin_1",
        true,
        unexpected_query,
        unexpected_query,
    )
}

#[test]
fn password_disabled_and_unfocused_controls_are_always_rejected() {
    assert_eq!(
        check_access(true, true, true),
        Err(FallbackReason::Password)
    );
    assert_eq!(
        check_access(false, false, true),
        Err(FallbackReason::UnsupportedField)
    );
    assert_eq!(
        check_access(false, true, false),
        Err(FallbackReason::FocusChanged)
    );
    assert_eq!(check_access(false, true, true), Ok(()));
}

#[test]
fn editable_search_requires_both_text_and_writable_value() {
    assert_eq!(identify_editor(EDIT), Ok(FieldKind::Editor));
    assert_eq!(
        identify_editor(Control {
            writable: Some(false),
            ..EDIT
        }),
        Err(FallbackReason::UnsupportedField)
    );
    for (has_text, writable, allowed) in [
        (true, Some(true), true),
        (false, Some(true), false),
        (true, None, false),
        (true, Some(false), false),
    ] {
        let control = Control {
            role: UIA_ComboBoxControlTypeId,
            has_text,
            writable,
            ..EDIT
        };
        assert_eq!(
            identify_editor(control),
            if allowed {
                Ok(FieldKind::Editor)
            } else {
                Err(FallbackReason::UnsupportedField)
            }
        );
    }
}

#[test]
fn an_ordinary_document_still_needs_an_active_caret() {
    let doc = Control {
        role: UIA_DocumentControlTypeId,
        writable: None,
        ..EDIT
    };
    for (caret, result) in [
        (Ok(true), Ok(FieldKind::Editor)),
        (Ok(false), Err(FallbackReason::UnsupportedField)),
        (
            Err(FallbackReason::FocusTimeout),
            Err(FallbackReason::FocusTimeout),
        ),
    ] {
        assert_eq!(
            doc.classify("Editor", true, unexpected_query, || caret),
            result
        );
    }
}

#[test]
fn cross_process_console_requires_its_own_text_area_and_verified_parent() {
    let console = Control {
        role: UIA_DocumentControlTypeId,
        id: "Text Area",
        writable: None,
        ..EDIT
    };
    for same_process in [true, false] {
        assert_eq!(
            console.classify(CONSOLE, same_process, || Ok(true), unexpected_query),
            Ok(FieldKind::Terminal)
        );
        assert_eq!(
            console.classify(CONSOLE, same_process, || Ok(false), unexpected_query),
            Err(FallbackReason::UnsupportedField)
        );
    }
    assert_eq!(
        console.classify("Editor", false, unexpected_query, unexpected_query),
        Err(FallbackReason::FocusChanged)
    );
    assert_eq!(
        EDIT.classify(CONSOLE, false, unexpected_query, unexpected_query),
        Err(FallbackReason::FocusChanged)
    );
    let other_doc = Control {
        id: "Another area",
        ..console
    };
    assert_eq!(
        other_doc.classify(CONSOLE, false, unexpected_query, unexpected_query),
        Err(FallbackReason::UnsupportedField)
    );
}

#[test]
fn windows_terminal_needs_a_visible_term_control_in_the_same_host() {
    const PANE: Control<'static> = Control {
        role: UIA_TextControlTypeId,
        class: "TermControl",
        writable: None,
        ..EDIT
    };
    let classify = |control: Control<'_>| {
        control.classify(WINDOWS_TERMINAL, true, unexpected_query, unexpected_query)
    };
    assert_eq!(classify(PANE), Ok(FieldKind::Terminal));
    assert_eq!(classify(EDIT), Ok(FieldKind::Editor));
    for control in [
        Control {
            role: UIA_EditControlTypeId,
            ..PANE
        },
        Control {
            class: "TextBlock",
            ..PANE
        },
        Control {
            has_text: false,
            ..PANE
        },
        Control {
            offscreen: true,
            ..PANE
        },
    ] {
        assert_eq!(classify(control), Err(FallbackReason::UnsupportedField));
    }
    assert_eq!(identify_editor(PANE), Err(FallbackReason::UnsupportedField));
    assert_eq!(
        PANE.classify(WINDOWS_TERMINAL, false, unexpected_query, unexpected_query),
        Err(FallbackReason::FocusChanged)
    );
}

#[test]
fn xterm_class_only_restricts_an_existing_input() {
    let field = Control {
        class: "helper xterm-helper-textarea active",
        ..EDIT
    };
    assert_eq!(
        identify_editor(Control {
            role: UIA_TextControlTypeId,
            ..field
        }),
        Err(FallbackReason::UnsupportedField)
    );
    assert_eq!(identify_editor(field), Ok(FieldKind::Terminal));
    assert_eq!(
        identify_editor(Control {
            class: "not-xterm-helper-textarea",
            ..EDIT
        }),
        Ok(FieldKind::Editor)
    );
}
