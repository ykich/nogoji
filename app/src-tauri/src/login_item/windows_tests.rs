//! The startup refresh on Windows: an item in a folder other users or a
//! sync service may change is removed, whether it is on or stopped in Task
//! Manager; any other problem leaves it as it is.

use std::cell::{Cell, RefCell};

use super::*;

/// The sign-in item in memory, recording the calls made.
struct Fake {
    /// On: there and not stopped in Task Manager.
    enabled: Cell<bool>,
    /// There, for this copy (stopped or not).
    here: Cell<bool>,
    points_fails: bool,
    disable_fails: bool,
    calls: RefCell<Vec<&'static str>>,
}

impl Fake {
    fn on() -> Self {
        Self {
            enabled: Cell::new(true),
            here: Cell::new(true),
            points_fails: false,
            disable_fails: false,
            calls: RefCell::new(Vec::new()),
        }
    }

    /// There for this copy, but stopped in Task Manager.
    fn stopped() -> Self {
        let fake = Self::on();
        fake.enabled.set(false);
        fake
    }

    /// Not there at all.
    fn absent() -> Self {
        let fake = Self::stopped();
        fake.here.set(false);
        fake
    }
}

impl LoginItems for Fake {
    fn is_enabled(&self) -> Result<bool, String> {
        self.calls.borrow_mut().push("is_enabled");
        Ok(self.enabled.get())
    }
    fn enable(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("enable");
        self.enabled.set(true);
        self.here.set(true);
        Ok(())
    }
    fn disable(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("disable");
        if self.disable_fails {
            return Err("could not delete".to_owned());
        }
        self.enabled.set(false);
        self.here.set(false);
        Ok(())
    }
    fn points_here(&self) -> Result<bool, String> {
        self.calls.borrow_mut().push("points_here");
        if self.points_fails {
            return Err("could not read".to_owned());
        }
        Ok(self.here.get())
    }
}

const UNSAFE: [LocationProblem; 2] = [LocationProblem::SharedFolder, LocationProblem::SyncedFolder];

/// The problems that may pass or that say nothing about others changing
/// the folder.
const OTHERS: [LocationProblem; 8] = [
    LocationProblem::OtherAccount,
    LocationProblem::UserUnknown,
    LocationProblem::NotLocal,
    LocationProblem::NotInstalled,
    LocationProblem::OtherName,
    LocationProblem::UnusablePath,
    LocationProblem::PermissionsUnreadable,
    LocationProblem::TooManyFiles,
];

#[test]
fn an_item_in_a_folder_others_may_change_is_turned_off() {
    for problem in UNSAFE {
        let items = Fake::on();
        let refresh = refresh_with(&items, false, || Err(problem));
        assert_eq!(refresh, Refresh::Removed(problem));
        assert!(!items.here.get(), "{problem:?}");
        assert_eq!(
            *items.calls.borrow(),
            ["is_enabled", "points_here", "disable"]
        );
    }
    assert_eq!(
        Refresh::Removed(LocationProblem::SharedFolder).log_line(),
        "login_item at startup: was on, turned off as unsafe (SharedFolder)"
    );
}

#[test]
fn a_stopped_item_in_such_a_folder_is_removed_too() {
    for problem in UNSAFE {
        let items = Fake::stopped();
        let refresh = refresh_with(&items, false, || Err(problem));
        assert_eq!(refresh, Refresh::RemovedWhileOff(problem));
        assert!(!items.here.get(), "{problem:?}");
        assert_eq!(
            *items.calls.borrow(),
            ["is_enabled", "points_here", "disable"]
        );
    }
    assert_eq!(
        Refresh::RemovedWhileOff(LocationProblem::SyncedFolder).log_line(),
        "login_item at startup: was stopped, its entry removed as unsafe (SyncedFolder)"
    );
}

#[test]
fn a_stopped_item_is_otherwise_left_as_it_is() {
    for location in [Ok(()), Err(LocationProblem::PermissionsUnreadable)] {
        let items = Fake::stopped();
        assert_eq!(refresh_with(&items, false, || location), Refresh::Off);
        assert!(items.here.get());
        assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
    }
}

#[test]
fn a_failed_removal_is_reported_as_that_step() {
    for items in [
        Fake {
            disable_fails: true,
            ..Fake::on()
        },
        Fake {
            disable_fails: true,
            ..Fake::stopped()
        },
    ] {
        let refresh = refresh_with(&items, false, || Err(LocationProblem::SharedFolder));
        assert_eq!(refresh, Refresh::Failed(FailedStep::Remove));
    }
}

/// The real backend checks the account in `points_here` (as in every
/// other call) before anything else, and the location check checks it
/// again, so a read as another user fails here and nothing is removed.
#[test]
fn a_failed_read_of_the_target_is_reported_as_that_step() {
    let on = Fake {
        points_fails: true,
        ..Fake::on()
    };
    let refresh = refresh_with(&on, false, || Err(LocationProblem::SharedFolder));
    assert_eq!(refresh, Refresh::Failed(FailedStep::CheckTarget));
    assert!(on.here.get());

    let stopped = Fake {
        points_fails: true,
        ..Fake::stopped()
    };
    let refresh = refresh_with(&stopped, false, || panic!("not asked"));
    assert_eq!(refresh, Refresh::Failed(FailedStep::CheckTarget));
    assert_eq!(
        refresh.log_line(),
        "login_item at startup: failed (CheckTarget)"
    );
}

#[test]
fn other_problems_keep_the_item_as_it_is() {
    for problem in OTHERS {
        let items = Fake::on();
        assert_eq!(
            refresh_with(&items, false, || Err(problem)),
            Refresh::Kept(problem)
        );
        assert!(items.enabled.get(), "{problem:?}");
        assert_eq!(*items.calls.borrow(), ["is_enabled"], "{problem:?}");
    }
}

#[test]
fn an_item_that_is_not_there_is_not_checked_or_touched() {
    let items = Fake::absent();
    let refresh = refresh_with(&items, false, || panic!("not asked when absent"));
    assert_eq!(refresh, Refresh::Off);
    assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
}

#[test]
fn an_unsafe_item_for_another_copy_is_left_alone() {
    let items = Fake::on();
    items.here.set(false);
    let refresh = refresh_with(&items, false, || Err(LocationProblem::SharedFolder));
    assert_eq!(refresh, Refresh::Kept(LocationProblem::SharedFolder));
    assert!(items.enabled.get());
    assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
}
