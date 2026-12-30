use super::*;
use std::cell::{Cell, RefCell};

fn launch() -> Result<Destination, LaunchError> {
    Ok(Destination::Application)
}

fn batch(report: &Report, queue: &[Extension], assigned: &[Extension]) -> Feedback {
    report.finish(
        &Task::Associate(queue.to_vec(), Confirmation::Batch),
        assigned,
        Duration::from_millis(750),
    )
}

#[test]
fn opens_settings_once_and_checks_each_result_before_advancing() {
    let mut launches = 0;
    let assigned = RefCell::new(vec!["7z"]);
    let queue = ["zip", "7z", "rar", "zip"];
    let report = run(
        &queue,
        &AtomicBool::new(false),
        |ext| assigned.borrow().contains(&ext),
        || {
            launches += 1;
            launch()
        },
        |ext, _| {
            assigned.borrow_mut().push(ext);
            Ok(())
        },
    );
    assert_eq!(launches, 1);
    assert!(
        batch(&report, &queue, &assigned.borrow())
            .message
            .contains("全部关联")
    );
    assert_eq!(assigned.into_inner(), ["7z", "zip", "rar"]);
}

#[test]
fn handles_the_entire_format_list_in_one_session() {
    let mut applied = vec![];
    let mut launched = 0;
    let report = run(
        ARCHIVE_EXTENSIONS,
        &AtomicBool::new(false),
        |_| false,
        || {
            launched += 1;
            launch()
        },
        |ext, _| {
            applied.push(ext);
            Ok(())
        },
    );
    assert_eq!(launched, 1);
    assert_eq!(applied, ARCHIVE_EXTENSIONS);
    assert!(!batch(&report, ARCHIVE_EXTENSIONS, &applied).error);
}

#[test]
fn waits_for_a_delayed_change_in_both_modes() {
    for mode in [Confirmation::Batch, Confirmation::InSettings] {
        let reads = Cell::new(0);
        verify(
            "tgz",
            &AtomicBool::new(false),
            mode,
            Duration::from_secs(1),
            |_| {
                reads.set(reads.get() + 1);
                reads.get() == 2
            },
        )
        .unwrap();
        assert_eq!(reads.get(), 2);
    }
}

#[test]
fn skips_unconfirmed_and_missing_rows_and_counts_effective_defaults() {
    let queue = ["xz", "tgz", "tbz2", "txz", "zst"];
    let mut applied = vec![];
    let report = run(
        &queue,
        &AtomicBool::new(false),
        |_| false,
        launch,
        |ext, _| {
            applied.push(ext);
            match ext {
                "tgz" => Err(Interrupted::Unconfirmed),
                "tbz2" => Err(Interrupted::MissingRow),
                _ => Ok(()),
            }
        },
    );
    assert_eq!(applied, queue);
    let feedback = batch(&report, &queue, &["xz", "txz", "zst"]);
    assert!(feedback.message.contains("3/5"));
    assert_eq!(feedback.next, Next::Settings);
    assert!(
        feedback
            .diagnostic
            .contains(".tgz=Unconfirmed,.tbz2=MissingRow")
    );
    assert!(feedback.diagnostic.contains("remaining=tgz,tbz2"));
}

#[test]
fn final_check_catches_a_reverted_default_and_a_late_success() {
    let queue = ["xz", "tgz", "txz"];
    let report = run(
        &queue,
        &AtomicBool::new(false),
        |_| false,
        launch,
        |ext, _| {
            if ext == "tgz" {
                Err(Interrupted::Unconfirmed)
            } else {
                Ok(())
            }
        },
    );
    let feedback = batch(&report, &queue, &["tgz", "txz"]);
    assert!(feedback.message.contains("2/3") && feedback.message.contains(".xz"));
    assert!(!feedback.message.contains(".tgz"));
    assert_eq!(feedback.next, Next::Confirm);
    assert!(!batch(&report, &queue, &queue).error);
}

#[test]
fn dismissing_manual_confirmation_stops_the_queue() {
    let stop = AtomicBool::new(false);
    let mut asked = Vec::new();
    let queue = ["xz", "tgz"];
    let report = run(
        &queue,
        &stop,
        |_| false,
        launch,
        |ext, _| {
            asked.push(ext);
            verify(ext, &stop, Confirmation::InSettings, Duration::ZERO, |_| {
                false
            })
        },
    );
    let feedback = report.finish(
        &Task::Associate(queue.to_vec(), Confirmation::InSettings),
        &[],
        Duration::ZERO,
    );
    assert_eq!(asked, ["xz"]);
    assert!(!feedback.error);
    assert_eq!(feedback.next, Next::Confirm);
}

#[test]
fn a_failed_second_choice_reports_the_extension_and_partial_count() {
    let queue = ["zip", "7z", "rar"];
    let report = run(
        &queue,
        &AtomicBool::new(false),
        |_| false,
        launch,
        |ext, _| match ext {
            "zip" => Ok(()),
            "7z" => Err(Interrupted::Choice),
            _ => panic!("must stop on ambiguous selection"),
        },
    );
    let feedback = batch(&report, &queue, &["zip"]);
    assert!(feedback.message.contains("1/3") && feedback.message.contains(".7z"));
    assert_eq!(feedback.next, Next::Settings);
}

#[test]
fn no_launch_for_already_assigned_or_cancelled_queue() {
    for stopped in [false, true] {
        let report = run(
            &["zip"],
            &AtomicBool::new(stopped),
            |_| !stopped,
            || panic!("should not launch settings"),
            |_, _| panic!("unexpected picker"),
        );
        assert!(report.launch.is_none());
        assert_eq!(report.stopped, stopped);
    }
}

#[test]
fn incomplete_or_dismissed_picker_never_advances() {
    for issue in [
        Interrupted::Automation,
        Interrupted::Settings,
        Interrupted::Picker,
        Interrupted::Choice,
        Interrupted::Return,
        Interrupted::Focus,
        Interrupted::Stopped,
    ] {
        let mut asked = vec![];
        let queue = ["zip", "7z", "rar"];
        let report = run(
            &queue,
            &AtomicBool::new(false),
            |_| false,
            launch,
            |ext, _| {
                asked.push(ext);
                Err(issue)
            },
        );
        let feedback = batch(&report, &queue, &[]);
        assert_eq!(asked, ["zip"]);
        assert!(feedback.message.contains(".zip"));
        assert_eq!(
            feedback.next,
            match issue {
                Interrupted::Focus => Next::Batch,
                Interrupted::Stopped => Next::Confirm,
                _ => Next::Settings,
            }
        );
    }
}

#[test]
fn unsupported_page_never_opens_a_picker() {
    for result in [
        Ok(Destination::General),
        Err(LaunchError::Settings),
        Err(LaunchError::Registration),
    ] {
        let report = run(
            &["zip"],
            &AtomicBool::new(false),
            |_| false,
            || result,
            |_, _| panic!("no matching application page"),
        );
        let feedback = batch(&report, &["zip"], &[]);
        assert_eq!(feedback.next, Next::Settings);
        assert_eq!(feedback.error, result.is_err());
    }
}

#[test]
fn unknown_row_layout_stops_after_two_consecutive_misses() {
    let mut asked = vec![];
    let report = run(
        ARCHIVE_EXTENSIONS,
        &AtomicBool::new(false),
        |_| false,
        launch,
        |ext, _| {
            asked.push(ext);
            Err(Interrupted::MissingRow)
        },
    );
    assert_eq!(asked, &ARCHIVE_EXTENSIONS[..2]);
    assert_eq!(batch(&report, ARCHIVE_EXTENSIONS, &[]).next, Next::Settings);
}

#[test]
fn closing_the_guide_prevents_new_prompts() {
    let stop = AtomicBool::new(false);
    let mut asked = vec![];
    let report = run(
        &["zip", "7z"],
        &stop,
        |_| false,
        launch,
        |ext, _| {
            asked.push(ext);
            stop.store(true, Ordering::Relaxed);
            Ok(())
        },
    );
    assert_eq!(asked, ["zip"]);
    assert!(report.stopped);
    let during_launch = AtomicBool::new(false);
    run(
        &["zip"],
        &during_launch,
        |_| false,
        || {
            during_launch.store(true, Ordering::Relaxed);
            launch()
        },
        |_, _| panic!("cancelled during launch"),
    );
}

#[test]
fn diagnostics_only_include_structured_fields() {
    let report = Report::launched(Err(LaunchError::Settings));
    let text = batch(&report, &["zip"], &[]).diagnostic;
    assert!(text.contains("Windows ") && text.contains("UI="));
    assert!(text.contains("Settings") && text.contains("elapsed=750ms"));
    assert!(text.contains("verified=0/1"));
    assert!(!text.contains(['\\', ':', '@']));
}
