//! A `layouts.json` a test sets, read through `Deps.read_text`.

use std::cell::RefCell;
use std::io;
use std::path::Path;

thread_local! {
    /// What `layouts.json` holds for [`read_layouts`]; `None` is no file.
    static FILE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// `Deps.read_text` that reads what [`layouts_hold`] last set, whatever the path.
pub fn read_layouts(_: &Path) -> io::Result<Option<String>> {
    Ok(FILE.with(|f| f.borrow().clone()))
}

/// `layouts.json` holds `text` from now on; `None` is no file.
pub fn layouts_hold(text: Option<&str>) {
    FILE.with(|f| *f.borrow_mut() = text.map(str::to_string));
}
