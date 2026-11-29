//! The round-trip check shared by `round_trip.rs` and the local real-brain test: the store's
//! own comparison ([`compare_spike`]), failing on any difference.

use std::path::Path;

use moa_store::accounts::AccountMap;
use moa_store::compare::{TimeMode, compare_spike};
use moa_store::import::RecordNote;

/// Compares the export at `out` with the spike brain at `spike` it came from, and panics with
/// the report's contents-free text on any difference. Returns how many records the import
/// warned about and the comparison left out, so the caller can assert on it or print it.
pub fn assert_round_trip_with(
    spike: &Path,
    out: &Path,
    import_notes: &[RecordNote],
    mode: &TimeMode,
    accounts: Option<&AccountMap>,
) -> usize {
    let report = compare_spike(spike, out, import_notes, mode, accounts)
        .unwrap_or_else(|e| panic!("the comparison couldn't run: {e}"));
    assert!(report.differences.is_empty(), "{}", report.render_text());
    report.excluded
}
