//! Laravel pagination methods for the framework's serialized view data.

use std::{borrow::Cow, fmt, iter::FusedIterator};

use serde_json::Value;

mod urls;
mod views;

pub use views::builtin_view;

const DEFAULT_SIDE: u64 = 3;

/// The kind of paginator inferred from the framework's JSON fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaginatorKind {
    /// A numbered paginator that knows the total number of items.
    LengthAware,
    /// A numbered paginator that knows whether there is a next page.
    Simple,
    /// A paginator that navigates by opaque cursors.
    Cursor,
}

/// A required paginator field was absent or had an invalid value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidPaginator(&'static str);

impl fmt::Display for InvalidPaginator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "invalid paginator field: {}", self.0)
    }
}

impl std::error::Error for InvalidPaginator {}

#[derive(Clone, Debug)]
struct PageUrls<'a> {
    prefix: Cow<'a, str>,
    fragment: Cow<'a, str>,
}

impl<'a> PageUrls<'a> {
    fn from_first_url(path: &str, first_url: &'a str) -> Option<Self> {
        // The framework writes the page parameter last, immediately before the fragment.
        let (base, fragment) = first_url.split_at(first_url.find('#').unwrap_or(first_url.len()));
        let path = path.split('#').next()?;
        let separator = if path.contains('?') { '&' } else { '?' };
        let query = base.strip_prefix(path)?.strip_prefix(separator)?;
        let (name, value) = query.rsplit('&').next()?.split_once('=')?;
        if value != "1" || name.contains('?') {
            return None;
        }
        Some(Self {
            prefix: Cow::Borrowed(base.strip_suffix('1')?),
            fragment: Cow::Borrowed(fragment),
        })
    }

    // Number clamping follows Illuminate/Pagination/AbstractPaginator.php (MIT).
    fn url(&self, page: i128) -> String {
        format!("{}{}{}", self.prefix, page.max(1), self.fragment)
    }
}

#[derive(Clone, Debug)]
struct Numbered<'a> {
    current: u64,
    first_item: Option<u64>,
    last_item: Option<u64>,
    urls: PageUrls<'a>,
    length: Option<Length>,
}

#[derive(Clone, Debug)]
struct Length {
    total: u64,
    last_page: u64,
    side: u64,
}

// Navigation semantics follow Illuminate/Pagination/{AbstractPaginator,LengthAwarePaginator,
// Paginator,CursorPaginator}.php (MIT).
/// A borrowed page of items with Laravel's navigation methods.
///
/// This model consumes the framework's serialized paginator fields. Rendering `links()`
/// uses the view and window in its returned descriptor.
#[derive(Clone, Debug)]
pub struct PaginatorView<'a> {
    path: &'a str,
    fragment: Option<Cow<'a, str>>,
    items: &'a [Value],
    per_page: u64,
    previous: Option<&'a str>,
    next: Option<&'a str>,
    updated_previous: Option<String>,
    updated_next: Option<String>,
    numbered: Option<Numbered<'a>>,
}

impl<'a> PaginatorView<'a> {
    /// Reads the wire format of a length-aware, simple, or cursor paginator.
    pub fn from_json(value: &'a Value) -> Result<Self, InvalidPaginator> {
        let field = |key| value.get(key).ok_or(InvalidPaginator(key));
        let number = |key| field(key)?.as_u64().ok_or(InvalidPaginator(key));
        let positive =
            |key| number(key).and_then(|n| (n > 0).then_some(n).ok_or(InvalidPaginator(key)));
        let string = |key| field(key)?.as_str().ok_or(InvalidPaginator(key));
        let optional_number = |key| match field(key)? {
            Value::Null => Ok(None),
            number => number.as_u64().map(Some).ok_or(InvalidPaginator(key)),
        };
        let optional_string = |key| match field(key)? {
            Value::Null => Ok(None),
            string => string.as_str().map(Some).ok_or(InvalidPaginator(key)),
        };

        let path = string("path")?;
        let numbered = if value.get("current_page").is_some() {
            let length = if value.get("total").is_some() || value.get("last_page").is_some() {
                Some(Length {
                    total: number("total")?,
                    last_page: positive("last_page")?,
                    side: DEFAULT_SIDE,
                })
            } else {
                None
            };
            let urls = PageUrls::from_first_url(path, string("first_page_url")?)
                .ok_or(InvalidPaginator("first_page_url"))?;
            Some(Numbered {
                current: positive("current_page")?,
                first_item: optional_number("from")?,
                last_item: optional_number("to")?,
                urls,
                length,
            })
        } else {
            optional_string("prev_cursor")?;
            optional_string("next_cursor")?;
            None
        };

        Ok(Self {
            path,
            fragment: path.split_once('#').map(|(_, value)| Cow::Borrowed(value)),
            items: field("data")?.as_array().ok_or(InvalidPaginator("data"))?,
            per_page: positive("per_page")?,
            previous: optional_string("prev_page_url")?,
            next: optional_string("next_page_url")?,
            updated_previous: None,
            updated_next: None,
            numbered,
        })
    }

    /// Returns the pagination strategy.
    pub fn kind(&self) -> PaginatorKind {
        match &self.numbered {
            Some(page) if page.length.is_some() => PaginatorKind::LengthAware,
            Some(_) => PaginatorKind::Simple,
            None => PaginatorKind::Cursor,
        }
    }

    /// Returns the serialized items on this page in their original order.
    pub fn items(&self) -> &'a [Value] {
        self.items
    }

    /// Returns the number of items on this page.
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// Returns the total number of items for a length-aware paginator.
    pub fn total(&self) -> Option<u64> {
        self.length().map(|length| length.total)
    }

    /// Returns the page size.
    pub fn per_page(&self) -> u64 {
        self.per_page
    }

    /// Returns the 1-based current page for a numbered paginator.
    pub fn current_page(&self) -> Option<u64> {
        self.numbered.as_ref().map(|page| page.current)
    }

    /// Returns the last page number for a length-aware paginator.
    pub fn last_page(&self) -> Option<u64> {
        self.length().map(|length| length.last_page)
    }

    /// Returns the 1-based position of the first item on a nonempty numbered page.
    pub fn first_item(&self) -> Option<u64> {
        self.numbered.as_ref()?.first_item
    }

    /// Returns the 1-based position of the last item on a nonempty numbered page.
    pub fn last_item(&self) -> Option<u64> {
        self.numbered.as_ref()?.last_item
    }

    /// Returns whether there is another page before or after this one.
    ///
    /// An empty cursor page with no serialized edges is treated as a single page.
    pub fn has_pages(&self) -> bool {
        !self.on_first_page() || self.has_more_pages()
    }

    /// Returns whether there is a next page.
    pub fn has_more_pages(&self) -> bool {
        match &self.numbered {
            Some(page) if let Some(length) = &page.length => page.current < length.last_page,
            _ => self.next.is_some(),
        }
    }

    /// Returns whether this is the first numbered page or has no previous cursor URL.
    pub fn on_first_page(&self) -> bool {
        self.current_page()
            .map_or_else(|| self.previous.is_none(), |page| page == 1)
    }

    /// Returns whether there is no next page.
    pub fn on_last_page(&self) -> bool {
        !self.has_more_pages()
    }

    /// Returns the serialized previous page URL, when available.
    pub fn previous_page_url(&self) -> Option<&'a str> {
        self.previous
    }

    /// Returns a numbered page URL, with nonpositive numbers clamped to 1.
    pub fn url(&self, page: impl Into<i128>) -> Option<String> {
        Some(self.numbered.as_ref()?.urls.url(page.into()))
    }

    /// Returns an inclusive, ordered range of numbered links, ascending or descending.
    ///
    /// A cursor paginator returns `None`. Links are generated as the iterator is consumed.
    pub fn get_url_range(
        &self,
        start: impl Into<i128>,
        end: impl Into<i128>,
    ) -> Option<PageUrlsIter<'a>> {
        Some(PageUrlsIter::new(
            self.numbered.as_ref()?.urls.clone(),
            start.into(),
            end.into(),
        ))
    }

    /// Returns the serialized next page URL, when available.
    pub fn next_page_url(&self) -> Option<&'a str> {
        self.next
    }

    /// Sets the number of adjacent pages on each side of the current numbered page.
    #[must_use]
    pub fn on_each_side(mut self, side: u64) -> Self {
        if let Some(length) = self.numbered.as_mut().and_then(|page| page.length.as_mut()) {
            length.side = side;
        }
        self
    }

    /// Returns the default Tailwind view and its recomputed pagination window.
    pub fn links(&self) -> PaginationLinks<'a> {
        let view = match self.kind() {
            PaginatorKind::LengthAware => "tailwind",
            PaginatorKind::Simple | PaginatorKind::Cursor => "simple-tailwind",
        };
        PaginationLinks {
            view,
            paginator: self.clone(),
        }
    }

    /// Returns the entries passed as `elements` to Laravel's numbered views.
    ///
    /// Each index preserves the key from Laravel's filtered array.
    pub fn elements(&self) -> impl Iterator<Item = (usize, PageElement<'a>)> {
        let windows = self.numbered.as_ref().and_then(|page| {
            let length = page.length.as_ref()?;
            Some((
                page.urls.clone(),
                windows(page.current, length.last_page, length.side),
            ))
        });
        let mut elements = [None, None, None, None, None];
        if let Some((urls, (first, slider, last))) = windows {
            let group = |(start, end): (u64, u64)| {
                PageElement::Pages(PageUrlsIter::new(urls.clone(), start.into(), end.into()))
            };
            elements = [
                Some(group(first)),
                slider.map(|_| PageElement::Gap),
                slider.map(group),
                last.map(|_| PageElement::Gap),
                last.map(group),
            ];
        }
        elements
            .into_iter()
            .enumerate()
            .filter_map(|(key, element)| element.map(|element| (key, element)))
    }

    fn fragment(&self) -> Option<&str> {
        self.fragment.as_deref()
    }

    fn set_fragment(&mut self, fragment: &str) {
        self.update_urls(|url| Some(urls::replace_fragment(url, fragment)));
        self.fragment = Some(Cow::Owned(fragment.to_owned()));
    }

    fn append_query(&mut self, arguments: &[urls::QueryArgument]) {
        let path = self.path;
        self.update_urls(|url| urls::append_query(path, url, arguments));
    }

    fn update_urls(&mut self, update: impl Fn(&str) -> Option<String>) {
        if let Some(numbered) = &mut self.numbered
            && let Some(url) = update(&numbered.urls.url(1))
        {
            let (base, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
            if let Some(prefix) = base.strip_suffix('1') {
                numbered.urls.prefix = Cow::Owned(prefix.to_owned());
                numbered.urls.fragment = Cow::Owned(fragment.to_owned());
            }
        }
        if let Some(url) = self.previous_url().and_then(&update) {
            self.updated_previous = Some(url);
        }
        if let Some(url) = self.next_url().and_then(&update) {
            self.updated_next = Some(url);
        }
    }

    fn previous_url(&self) -> Option<&str> {
        self.updated_previous
            .as_deref()
            .or(self.previous_page_url())
    }

    fn next_url(&self) -> Option<&str> {
        self.updated_next.as_deref().or(self.next_page_url())
    }

    fn length(&self) -> Option<&Length> {
        self.numbered.as_ref()?.length.as_ref()
    }
}

impl<'a> TryFrom<&'a Value> for PaginatorView<'a> {
    type Error = InvalidPaginator;

    fn try_from(value: &'a Value) -> Result<Self, Self::Error> {
        Self::from_json(value)
    }
}

impl<'a> IntoIterator for &PaginatorView<'a> {
    type Item = &'a Value;
    type IntoIter = std::slice::Iter<'a, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

/// The default view and its view data, ready to hand to the renderer.
#[derive(Clone, Debug)]
pub struct PaginationLinks<'a> {
    view: &'static str,
    paginator: PaginatorView<'a>,
}

impl<'a> PaginationLinks<'a> {
    /// Returns the name under the `pagination` view namespace.
    pub fn view(&self) -> &'static str {
        self.view
    }

    /// Returns the paginator supplied to the selected view.
    pub fn paginator(&self) -> &PaginatorView<'a> {
        &self.paginator
    }

    /// Returns the window entries with their Laravel array keys.
    pub fn elements(&self) -> impl Iterator<Item = (usize, PageElement<'a>)> {
        self.paginator.elements()
    }
}

/// One element of Laravel's numbered pagination window.
#[derive(Clone, Debug)]
pub enum PageElement<'a> {
    /// An ellipsis between groups of numbered links.
    Gap,
    /// A contiguous group of numbered links.
    Pages(PageUrlsIter<'a>),
}

impl<'a> PageElement<'a> {
    /// Returns whether the element represents an ellipsis.
    pub fn is_gap(&self) -> bool {
        matches!(self, Self::Gap)
    }

    /// Returns the page links if this is a group of numbered links.
    pub fn pages(&self) -> Option<PageUrlsIter<'a>> {
        match self {
            Self::Gap => None,
            Self::Pages(pages) => Some(pages.clone()),
        }
    }
}

/// An ordered iterator of page numbers and generated URLs.
#[derive(Clone, Debug)]
pub struct PageUrlsIter<'a> {
    urls: PageUrls<'a>,
    pages: std::ops::RangeInclusive<i128>,
    descending: bool,
}

impl<'a> PageUrlsIter<'a> {
    fn new(urls: PageUrls<'a>, start: i128, end: i128) -> Self {
        Self {
            urls,
            pages: start.min(end)..=start.max(end),
            descending: start > end,
        }
    }
}

impl Iterator for PageUrlsIter<'_> {
    type Item = (i128, String);

    fn next(&mut self) -> Option<Self::Item> {
        let page = if self.descending {
            self.pages.next_back()?
        } else {
            self.pages.next()?
        };
        Some((page, self.urls.url(page)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.pages.size_hint()
    }
}

impl FusedIterator for PageUrlsIter<'_> {}

type Bounds = (u64, u64);

// Illuminate/Pagination/UrlWindow.php (MIT).
fn windows(current: u64, last: u64, side: u64) -> (Bounds, Option<Bounds>, Option<Bounds>) {
    if u128::from(last) < u128::from(side) * 2 + 8 {
        return ((1, last), None, None);
    }

    let window = side + 4;
    let start = (1, 2);
    let finish = (last - 1, last);
    if current <= window {
        ((1, window + side), None, Some(finish))
    } else if current > last - window {
        (start, None, Some((last - (window + side - 1), last)))
    } else {
        (start, Some((current - side, current + side)), Some(finish))
    }
}

mod integration;

pub use integration::{PaginationRuntime, template_value};
