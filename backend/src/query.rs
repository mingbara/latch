//! Shared types for directory query ports.

/// The backing store could not complete a read.
#[derive(Debug, thiserror::Error)]
#[error("directory query failed")]
pub(crate) struct QueryUnavailable;

/// A validated one-based window into an ordered directory.
pub(crate) struct PageWindow {
    /// Current page number.
    page: u32,
    /// Maximum item count per page.
    per_page: u32,
}

/// Validates and supplies bounds for directory reads.
impl PageWindow {
    /// Return a window if the page is positive and the size is between 1 and 100.
    pub(crate) fn new(page: u32, per_page: u32) -> Option<Self> {
        (page > 0 && (1..=100).contains(&per_page)).then_some(Self { page, per_page })
    }

    /// Return the maximum number of rows to load.
    pub(crate) fn limit(&self) -> i64 {
        i64::from(self.per_page)
    }

    /// Return the number of rows preceding this page.
    pub(crate) fn offset(&self) -> i64 {
        i64::from(self.page - 1) * self.limit()
    }

    /// Return the current page number and requested size.
    pub(crate) fn bounds(&self) -> (u32, u32) {
        (self.page, self.per_page)
    }
}

#[cfg(test)]
mod tests {
    //! Boundary coverage for directory page validation.

    use super::PageWindow;

    #[test]
    fn rejects_zero_page_and_sizes_outside_the_supported_range() {
        assert!(PageWindow::new(0, 1).is_none());
        assert!(PageWindow::new(1, 0).is_none());
        assert!(PageWindow::new(1, 101).is_none());
    }

    #[test]
    fn accepts_boundary_sizes_and_computes_large_offsets() {
        let first = PageWindow::new(1, 1).expect("minimum valid page and size");
        assert_eq!((first.offset(), first.limit()), (0, 1));
        let last = PageWindow::new(u32::MAX, 100).expect("maximum valid page and size");
        assert_eq!((last.offset(), last.limit()), (429_496_729_400, 100));
    }
}
