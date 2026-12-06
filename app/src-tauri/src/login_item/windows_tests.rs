//! The startup refresh on Windows: an item for this executable in a folder
//! other users or a sync service may change is removed, whether it is on
//! or stopped in Task Manager, and whatever else the location check says;
//! any other problem leaves it as it is.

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

/// Problems with who nogoji runs as: its HKCU is not the signed-in
/// user's, so the item there is not looked at.
const ACCOUNT: [LocationProblem; 2] = [LocationProblem::OtherAccount, LocationProblem::UserUnknown];

/// The other problems the location check may give that say nothing about
/// whether others may change the folder.
const OTHERS: [LocationProblem; 7] = [
    LocationProblem::NotLocal,
    LocationProblem::NotInstalled,
    LocationProblem::NotDefaultFolder,
    LocationProblem::OtherName,
    LocationProblem::UnusablePath,
    LocationProblem::PermissionsUnreadable,
    LocationProblem::TooManyFiles,
];

fn safe() -> Option<LocationProblem> {
    None
}

/// Found by the location check: removed without the folder checked again,
/// so a second check that cannot read it does not keep the item.
#[test]
fn an_item_in_a_folder_others_may_change_is_turned_off() {
    for problem in UNSAFE {
        let items = Fake::on();
        let refresh = refresh_with(&items, false, || Err(problem), || panic!("not asked again"));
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
        let refresh = refresh_with(
            &items,
            false,
            || panic!("not asked when off"),
            || Some(problem),
        );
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

/// A writable folder whose uninstall.exe was deleted used to read as "not
/// installed" and keep the item: the folder check is asked on its own.
#[test]
fn an_unsafe_folder_is_removed_whatever_the_location_check_said() {
    for problem in OTHERS {
        let on = Fake::on();
        let refresh = refresh_with(
            &on,
            false,
            || Err(problem),
            || Some(LocationProblem::SharedFolder),
        );
        assert_eq!(
            refresh,
            Refresh::Removed(LocationProblem::SharedFolder),
            "{problem:?}"
        );
        assert!(!on.here.get(), "{problem:?}");
    }
    let stopped = Fake::stopped();
    let refresh = refresh_with(
        &stopped,
        false,
        || panic!("not asked when off"),
        || Some(LocationProblem::SyncedFolder),
    );
    assert_eq!(
        refresh,
        Refresh::RemovedWhileOff(LocationProblem::SyncedFolder)
    );
}

/// Outside the default folders, a folder that could not be checked to the
/// end is removed as not a default one (`autostart::unsafe_location`
/// decides; the refresh carries its answer through).
#[test]
fn an_unchecked_item_outside_the_default_folders_is_removed() {
    let on = Fake::on();
    let refresh = refresh_with(
        &on,
        false,
        || Err(LocationProblem::NotDefaultFolder),
        || Some(LocationProblem::NotDefaultFolder),
    );
    assert_eq!(refresh, Refresh::Removed(LocationProblem::NotDefaultFolder));
    let stopped = Fake::stopped();
    let refresh = refresh_with(
        &stopped,
        false,
        || panic!("not asked when off"),
        || Some(LocationProblem::NotDefaultFolder),
    );
    assert_eq!(
        refresh,
        Refresh::RemovedWhileOff(LocationProblem::NotDefaultFolder)
    );
    assert!(!stopped.here.get());
}

/// As another account, `points_here` would fail its own account check:
/// it is not asked, and the item is kept, as before the folder check was
/// split off.
#[test]
fn an_item_seen_as_another_account_is_kept_without_reading_it() {
    for problem in ACCOUNT {
        let items = Fake {
            points_fails: true,
            ..Fake::on()
        };
        let refresh = refresh_with(&items, false, || Err(problem), || panic!("not asked"));
        assert_eq!(refresh, Refresh::Kept(problem));
        assert_eq!(*items.calls.borrow(), ["is_enabled"], "{problem:?}");
    }
}

#[test]
fn a_stopped_item_is_otherwise_left_as_it_is() {
    let items = Fake::stopped();
    let refresh = refresh_with(&items, false, || panic!("not asked when off"), safe);
    assert_eq!(refresh, Refresh::Off);
    assert!(items.here.get());
    assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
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
        // On: the location check finds it shared. Stopped: the folder
        // check does.
        let refresh = refresh_with(
            &items,
            false,
            || Err(LocationProblem::SharedFolder),
            || Some(LocationProblem::SharedFolder),
        );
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
    let refresh = refresh_with(
        &on,
        false,
        || Err(LocationProblem::SharedFolder),
        || panic!("not asked"),
    );
    assert_eq!(refresh, Refresh::Failed(FailedStep::CheckTarget));
    assert!(on.here.get());

    let stopped = Fake {
        points_fails: true,
        ..Fake::stopped()
    };
    let refresh = refresh_with(
        &stopped,
        false,
        || panic!("not asked"),
        || panic!("not asked"),
    );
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
            refresh_with(&items, false, || Err(problem), safe),
            Refresh::Kept(problem)
        );
        assert!(items.enabled.get(), "{problem:?}");
        assert_eq!(
            *items.calls.borrow(),
            ["is_enabled", "points_here"],
            "{problem:?}"
        );
    }
}

#[test]
fn an_item_in_a_safe_default_folder_is_rewritten_without_the_folder_asked_again() {
    let items = Fake::on();
    let refresh = refresh_with(&items, false, || Ok(()), || panic!("not asked"));
    assert_eq!(refresh, Refresh::Rewritten);
    assert_eq!(*items.calls.borrow(), ["is_enabled", "enable"]);
}

#[test]
fn an_item_that_is_not_there_is_not_checked_or_touched() {
    let items = Fake::absent();
    let refresh = refresh_with(
        &items,
        false,
        || panic!("not asked when off"),
        || panic!("not asked when absent"),
    );
    assert_eq!(refresh, Refresh::Off);
    assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
}

/// Off and not there for this copy, in a folder others may change: the
/// folder is not even asked, and nothing is removed.
#[test]
fn an_absent_item_stays_off_even_where_the_folder_is_unsafe() {
    let items = Fake::absent();
    let asked = Cell::new(false);
    let refresh = refresh_with(
        &items,
        false,
        || Err(LocationProblem::SharedFolder),
        || {
            asked.set(true);
            Some(LocationProblem::SharedFolder)
        },
    );
    assert_eq!(refresh, Refresh::Off);
    assert!(!asked.get());
    assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
}

#[test]
fn an_unsafe_item_for_another_copy_is_left_alone() {
    let items = Fake::on();
    items.here.set(false);
    let refresh = refresh_with(
        &items,
        false,
        || Err(LocationProblem::SharedFolder),
        || panic!("not asked for another copy"),
    );
    assert_eq!(refresh, Refresh::Kept(LocationProblem::SharedFolder));
    assert!(items.enabled.get());
    assert_eq!(*items.calls.borrow(), ["is_enabled", "points_here"]);
}
