use super::*;

#[test]
fn goal_controls_ignore_trailing_arguments() {
    for (args, command) in [
        ("SHOW extra", Command::Show),
        ("pause extra", Command::Edit(Edit::Pause)),
        ("resume extra", Command::Edit(Edit::Resume)),
        ("drop extra", Command::Edit(Edit::Drop)),
    ] {
        assert_eq!(parse(args), Ok(command));
    }
    assert_eq!(parse("budget"), Err(Error::Usage));
}

#[test]
fn budget_keeps_original_spelling_alongside_numeric_value() {
    for (args, raw, value) in [
        ("budget +0020", "+0020", NonZeroU64::new(20)),
        ("budget OFF", "OFF", None),
    ] {
        assert_eq!(parse(args), Ok(Command::Budget { tokens: value, raw }));
    }
}

#[test]
fn guided_and_contract_are_explicit_goal_forms() {
    assert_eq!(parse(""), Ok(Command::Show));
    assert_eq!(
        parse("GuIdEd\t an idea  with spacing "),
        Ok(Command::Edit(Edit::Guided("an idea  with spacing")))
    );
    assert_eq!(
        parse("CONTRACT\t a bounded task "),
        Ok(Command::Contract("a bounded task"))
    );
    assert_eq!(parse("guided "), Err(Error::MissingIdea));
    assert_eq!(parse("contract"), Err(Error::MissingTask));
    for (args, objective) in [
        ("finish the edits", "finish the edits"),
        ("set guided tour", "guided tour"),
        ("set contract review", "contract review"),
    ] {
        assert_eq!(
            parse(args),
            Ok(Command::Edit(Edit::Set {
                objective,
                token_budget: None,
            }))
        );
    }
}
