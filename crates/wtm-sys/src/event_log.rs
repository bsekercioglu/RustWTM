//! Follows a Windows event log: the matching records already in it, then new
//! ones as Windows writes them.

use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, ERROR_TIMEOUT, HANDLE,
};
use windows::Win32::System::EventLog::{
    EVT_HANDLE, EvtClose, EvtNext, EvtRender, EvtRenderEventXml, EvtSubscribe,
    EvtSubscribeStartAtOldestRecord,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::core::HSTRING;

use crate::Result;
use crate::handle::OwnedHandle;

/// Records read at once.
const BATCH: usize = 32;
/// A larger record is left out: crash records are a few kilobytes.
const MAX_RECORD_BYTES: u32 = 256 * 1024;

/// An event log handle closed on drop.
struct EventHandle(EVT_HANDLE);

impl Drop for EventHandle {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it exactly once.
        let _ = unsafe { EvtClose(self.0) };
    }
}

/// A subscription to the records of one log that match a query.
pub struct Subscription {
    // Closed before the event it signals: fields drop in this order.
    records: EventHandle,
    signal: OwnedHandle,
}

impl Subscription {
    /// Follows the records of `channel` that match the XPath `query`, from
    /// the oldest one.
    pub fn open(channel: &str, query: &str) -> Result<Self> {
        // SAFETY: no security attributes or name; the result is checked.
        let signal = OwnedHandle::new(unsafe { CreateEventW(None, true, true, None) }?);
        // SAFETY: the event outlives the subscription (see the field order),
        // both strings live through the call, and there is no callback.
        let records = unsafe {
            EvtSubscribe(
                None,
                Some(signal.raw()),
                &HSTRING::from(channel),
                &HSTRING::from(query),
                None,
                None,
                None,
                EvtSubscribeStartAtOldestRecord.0,
            )
        }?;
        Ok(Self {
            records: EventHandle(records),
            signal,
        })
    }

    /// Waits until records may be ready, at most `timeout`. Call [`next`]
    /// until it is empty after this.
    ///
    /// [`next`]: Self::next
    pub fn wait(&self, timeout: Duration) {
        let handle: HANDLE = self.signal.raw();
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: we own the event, which stays open through both calls.
        // It is reset before reading, so a record that arrives while the
        // caller reads signals it again.
        unsafe {
            WaitForSingleObject(handle, millis);
            let _ = ResetEvent(handle);
        }
    }

    /// The next few records as XML, oldest first; `None` once all have been
    /// read. A record that cannot be rendered is left out.
    pub fn next(&self) -> Result<Option<Vec<String>>> {
        let mut raw = [0isize; BATCH];
        let mut count = 0u32;
        // SAFETY: the handle is open and the buffer and count are writable.
        let read = unsafe { EvtNext(self.records.0, &mut raw, 1000, 0, &mut count) };
        if let Err(e) = read {
            let done = [ERROR_NO_MORE_ITEMS, ERROR_TIMEOUT];
            return if done.iter().any(|d| e.code() == d.to_hresult()) {
                Ok(None)
            } else {
                Err(e.into())
            };
        }
        // Every handle is owned first, so each is closed.
        let events: Vec<EventHandle> = raw[..(count as usize).min(BATCH)]
            .iter()
            .map(|&h| EventHandle(EVT_HANDLE(h)))
            .collect();
        if events.is_empty() {
            return Ok(None);
        }
        Ok(Some(events.iter().filter_map(render).collect()))
    }
}

fn render(event: &EventHandle) -> Option<String> {
    let (mut bytes, mut properties) = (0u32, 0u32);
    // SAFETY: without a buffer the call only reports the size it needs.
    let sized = unsafe {
        EvtRender(
            None,
            event.0,
            EvtRenderEventXml.0,
            0,
            None,
            &mut bytes,
            &mut properties,
        )
    };
    let too_small = sized.is_err_and(|e| e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult());
    if !too_small || bytes > MAX_RECORD_BYTES {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    // SAFETY: the buffer holds at least `bytes` bytes, and the event is open.
    unsafe {
        EvtRender(
            None,
            event.0,
            EvtRenderEventXml.0,
            bytes,
            Some(buffer.as_mut_ptr().cast()),
            &mut bytes,
            &mut properties,
        )
    }
    .ok()?;
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(crate::utf16_lossy(&buffer[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_application_log_as_xml() {
        // Few records on purpose: only the first batch is read.
        let log = Subscription::open("Application", "*").unwrap();
        log.wait(Duration::from_secs(5));
        let records = log.next().unwrap().unwrap_or_default();
        assert!(records.len() <= BATCH);
        for record in &records {
            assert!(record.starts_with("<Event"), "{record}");
            assert!(record.contains("<TimeCreated SystemTime="), "{record}");
        }
    }

    #[test]
    fn a_query_without_matches_ends_at_once_and_a_bad_log_is_an_error() {
        let none = Subscription::open(
            "Application",
            "*[System[Provider[@Name='RustWTM test, never written']]]",
        )
        .unwrap();
        none.wait(Duration::from_millis(100));
        assert!(none.next().unwrap().is_none());
        assert!(Subscription::open("RustWTM-no-such-log", "*").is_err());
    }
}
