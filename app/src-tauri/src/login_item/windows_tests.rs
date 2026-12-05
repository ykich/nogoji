//! The startup refresh on Windows: an item in a folder other users may
//! change is turned off; any other problem leaves it as it is.

use std::cell::{Cell, RefCell};

use super::*;

/// The sign-in item in memory, recording the calls made.
struct Fake {
    enabled: Cell<bool>,
    disable_fails: bool,
    /// The item starts this copy.
    here: bool,
    calls: RefCell<Vec<&'static str>>,
}

impl Fake {
    fn on() -> Self {
        Self {
            enabled: Cell::new(true),
            disable_fails: false,
            here: true,
            calls: RefCell::new(Vec::new()),
        }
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
        Ok(())
    }
    fn disable(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("disable");
        if self.disable_fails {
            return Err("could not delete".to_owned());
        }
        self.enabled.set(false);
        Ok(())
    }
    fn points_here(&self) -> Result<bool, String> {
        self.calls.borrow_mut().push("points_here");
        Ok(self.here)
    }
}

#[test]
fn an_item_in_a_folder_others_may_change_is_turned_off() {
    let items = Fake::on();
    let refresh = refresh_with(&items, false, || Err(LocationProblem::SharedFolder));
    assert_eq!(refresh, Refresh::Removed(LocationProblem::SharedFolder));
    assert!(!items.enabled.get());
    assert_eq!(
        *items.calls.borrow(),
        ["is_enabled", "points_here", "disable"]
    );
    assert_eq!(
        refresh.log_line(),
        "login_item at startup: was on, turned off as unsafe (SharedFolder)"
    );
}

#[test]
fn a_failed_removal_is_reported_as_that_step() {
    let items = Fake {
        disable_fails: true,
        ..Fake::on()
    };
    let refresh = refresh_with(&items, false, || Err(LocationProblem::SharedFolder));
    assert_eq!(refresh, Refresh::Failed(FailedStep::Remove));
}

#[test]
fn other_problems_keep_the_item_as_it_is() {
    for problem in [
        LocationProblem::OtherAccount,
        LocationProblem::UserUnknown,
        LocationProblem::NotLocal,
        LocationProblem::NotInstalled,
        LocationProblem::OtherName,
        LocationProblem::UnusablePath,
        LocationProblem::PermissionsUnreadable,
    ] {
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
fn an_item_that_is_off_is_not_checked_or_touched() {
    let items = Fake::on();
    items.enabled.set(false);
    let refresh = refresh_with(&items, false, || panic!("not asked when off"));
    assert_eq!(refresh, Refresh::Off);
    assert_eq!(*items.calls.borrow(), ["is_enabled"]);
}

#[test]
fn an_unsafe_item_for_another_copy_is_left_alone() {
    let items = Fake {
        here: false,
        ..Fake::on()
    };
    let refresh = refresh_with(&items, false, || Err(LocationProblem::SharedFolder));
    assert_eq!(refresh, Refresh::Kept(LocationProblem::SharedFolder));
    assert!(items.enabled.get());
    assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
}
