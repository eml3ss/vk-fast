//! The anti-bot pause: after VK's challenge page every request waits
//! (`vk_hold_left`), growing with each strike. A method VK refuses for being
//! called too often rests alone (`rest_method`): VK answers the others.

use super::*;

/// VK lifts its limit by itself once a network stops sending it requests
/// for about five minutes (the check page's own mark lasts that long), and
/// every request in the meantime starts the wait again. So after a check
/// the app leaves VK alone: the first pause is a little longer than VK's,
/// and each check right after a pause doubles the next one.
pub(super) const HOLD_FIRST: Duration = Duration::from_secs(6 * 60);

pub(super) const HOLD_LONGEST: Duration = Duration::from_secs(30 * 60);

/// While VK limits the app's requests: until when, and how many checks in
/// a row have led here.
#[derive(Clone, Copy)]
pub(super) struct Hold {
    pub(super) until: Instant,
    pub(super) strikes: u32,
}

#[cfg(not(any(test, feature = "testing")))]
pub(super) static HOLD: Mutex<Option<Hold>> = Mutex::new(None);

#[cfg(not(any(test, feature = "testing")))]
pub(super) fn with_hold<T>(f: impl FnOnce(&mut Option<Hold>) -> T) -> Option<T> {
    HOLD.lock().ok().map(|mut slot| f(&mut slot))
}

// Tests run side by side: each keeps its own pause.
#[cfg(any(test, feature = "testing"))]
thread_local! {
    pub(super) static HOLD: std::cell::Cell<Option<Hold>> = const { std::cell::Cell::new(None) };
}

#[cfg(any(test, feature = "testing"))]
pub(super) fn with_hold<T>(f: impl FnOnce(&mut Option<Hold>) -> T) -> Option<T> {
    HOLD.with(|cell| {
        let mut slot = cell.get();
        let result = f(&mut slot);
        cell.set(slot);
        Some(result)
    })
}

pub(super) fn hold_length(strikes: u32) -> Duration {
    HOLD_FIRST
        .saturating_mul(1 << strikes.saturating_sub(1).min(8))
        .min(HOLD_LONGEST)
}

/// VK sent a request to its check. Requests that were already on their
/// way when the pause began do not make it longer.
pub(super) fn note_challenge() {
    let now = Instant::now();
    let started = with_hold(|slot| {
        if slot.is_some_and(|hold| hold.until > now) {
            return None;
        }
        let strikes = slot.map_or(1, |hold| hold.strikes.saturating_add(1));
        let length = hold_length(strikes);
        *slot = Some(Hold {
            until: now + length,
            strikes,
        });
        Some(length)
    })
    .flatten();
    if let Some(length) = started {
        crate::diagnostics::event(
            "session",
            &format!(
                "VK anti-bot check; no requests to VK for {} min",
                length.as_secs() / 60
            ),
        );
    }
}

/// VK answers again after a pause. An answer during one is to a request sent
/// before it began, and ends nothing.
pub(super) fn clear_challenge() {
    let now = Instant::now();
    if with_hold(|slot| slot.take_if(|hold| hold.until <= now).is_some()) == Some(true) {
        crate::diagnostics::event("session", "VK lets the app in again");
    }
}

/// How long background fills leave a method alone once VK refused it as
/// called too often.
const METHOD_REST: Duration = Duration::from_secs(60);

#[cfg(not(any(test, feature = "testing")))]
static RESTING: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

#[cfg(not(any(test, feature = "testing")))]
fn with_resting<T>(f: impl FnOnce(&mut Vec<(String, Instant)>) -> T) -> Option<T> {
    RESTING.lock().ok().map(|mut resting| f(&mut resting))
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    static RESTING: std::cell::RefCell<Vec<(String, Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(any(test, feature = "testing"))]
fn with_resting<T>(f: impl FnOnce(&mut Vec<(String, Instant)>) -> T) -> Option<T> {
    RESTING.with_borrow_mut(|resting| Some(f(resting)))
}

/// VK refused `method` for being called too often (codes 9 and 29). That is
/// about this method only, and only background fills leave it alone for a
/// while: what the user presses is always asked of VK.
pub(super) fn rest_method(method: &str) {
    with_resting(|resting| {
        resting.retain(|(name, _)| name != method);
        resting.push((method.to_owned(), Instant::now() + METHOD_REST));
    });
}

pub(super) fn method_rests(method: &str) -> bool {
    let now = Instant::now();
    with_resting(|resting| {
        resting.retain(|(_, until)| *until > now);
        resting.iter().any(|(name, _)| name == method)
    })
    .unwrap_or(false)
}

#[cfg(test)]
pub(super) fn end_method_rests() {
    with_resting(Vec::clear);
}

/// How long the app still leaves VK alone after its anti-bot check.
pub fn vk_hold_left() -> Option<Duration> {
    let now = Instant::now();
    with_hold(|slot| *slot)
        .flatten()
        .map(|hold| hold.until.saturating_duration_since(now))
        .filter(|left| !left.is_zero())
}

#[cfg(any(test, feature = "testing", feature = "screenshot"))]
pub fn hold_vk_for(length: Option<Duration>) {
    with_hold(|slot| {
        *slot = length.map(|length| Hold {
            until: Instant::now() + length,
            strikes: 1,
        })
    });
}

/// VK answered with its anti-bot check, or with "too many requests", instead
/// of what was asked: the pause begins.
pub fn sent_to_check(response: &crate::vk::http::Response) -> bool {
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|header| header.to_str().ok());
    let check = is_check(response.status().as_u16(), location);
    if check {
        note_challenge();
    }
    check
}

pub(super) fn is_check(status: u16, location: Option<&str>) -> bool {
    let page = |location: &str| {
        let path = location.split(['?', '#']).next().unwrap_or_default();
        path.ends_with("/challenge.html") || path.ends_with("/429.html")
    };
    status == 429 || (300..400).contains(&status) && location.is_some_and(page)
}
