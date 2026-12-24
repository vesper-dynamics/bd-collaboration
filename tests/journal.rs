//! Exercise host-scoped reads, relationship integrity and retention on restart.
use bd_collaboration::{Activity, Contribution::*, Error, Journal, Participant::*};

#[test]
fn restore_and_erase() -> Result<(), Error> {
    let mut log = Journal::new(Activity(8));
    let start = log.head();
    let message = log.append(
        Agent(1),
        Some(99),
        Message {
            text: "Change the greeting".into(),
            target: Some(1),
        },
    )?;
    let decision = log.append(
        Person(2),
        Some(97),
        Review {
            message,
            accepted: true,
        },
    )?;
    let bytes = log.checkpoint()?;
    assert!(matches!(
        Journal::restore(Activity(9), &bytes),
        Err(Error::Scope)
    ));
    assert!(Journal::restore(Activity(8), &bytes[..bytes.len() - 1]).is_err());
    let mut restored = Journal::restore(Activity(8), &bytes)?;
    assert_eq!(restored.since(message)?, log.since(message)?);
    restored.forget();
    assert_eq!(restored.since(start), Err(Error::Gap));
    assert_eq!(restored.since(decision)?, &[]);
    assert_eq!(
        restored.append(
            Person(2),
            None,
            Review {
                message,
                accepted: true
            }
        ),
        Err(Error::Gap)
    );
    let empty = Journal::restore(Activity(8), &restored.checkpoint()?)?;
    assert_eq!(empty.head(), decision);
    assert!(empty.since(empty.floor())?.is_empty());
    Ok(())
}

#[test]
fn rejected_writes_leave_the_cursor_intact() -> Result<(), Error> {
    let mut log = Journal::new(Activity(1));
    let foreign = Journal::new(Activity(2)).head();
    let start = log.head();
    for (message, error) in [(foreign, Error::Scope), (start, Error::Reference)] {
        assert_eq!(
            log.append(
                Person(1),
                None,
                Review {
                    message,
                    accepted: false
                }
            ),
            Err(error)
        );
    }
    assert_eq!(log.head(), start);
    let post = || Message {
        text: "Hello".into(),
        target: None,
    };
    for _ in 0..256 {
        log.append(Person(1), None, post())?;
    }
    assert_eq!(log.append(Person(1), None, post()), Err(Error::Capacity));
    assert_eq!(log.since(start)?.len(), 256);
    Ok(())
}
