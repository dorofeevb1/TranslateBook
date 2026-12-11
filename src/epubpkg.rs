//! EPUB package parsing: `META-INF/container.xml`, the OPF manifest, and the
//! spine.
//!
//! EPUB is a ZIP with two XML files in front of the content: `container.xml`
//! points at the OPF package, and the OPF lists every resource plus the spine,
//! which is the reading order. The loader uses the spine and nothing else, so
//! unlisted files, navigation documents, and images never reach the translator.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground.

use std::error::Error;
use std::fmt;

use crate::xhtml::attribute;

/// One resource from the OPF manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestItem {
    /// Manifest id, referenced by the spine.
    pub id: String,
    /// Path relative to the OPF directory.
    pub href: String,
    /// Media type, for example `application/xhtml+xml`.
    pub media_type: String,
    /// Space-separated properties, for example `nav`.
    pub properties: String,
}

/// Parsed OPF package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Package {
    /// `dc:title`, when present.
    pub title: Option<String>,
    /// `dc:language`, when present.
    pub language: Option<String>,
    /// Every manifest item.
    pub items: Vec<ManifestItem>,
    /// Manifest ids in spine order.
    pub spine: Vec<String>,
}

/// Returns the OPF path from `META-INF/container.xml`.
///
/// # Errors
///
/// Returns [`PackageError::MissingRootFile`] when the document has no
/// `rootfile` element with a non-empty `full-path`, which means the file is not
/// a usable EPUB container.
///
/// # Examples
///
/// ```
/// use booktrans::epubpkg::container_rootfile;
///
/// let xml = r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
/// assert_eq!(container_rootfile(xml)?, "OEBPS/content.opf");
/// # Ok::<(), booktrans::epubpkg::PackageError>(())
/// ```
pub fn container_rootfile(xml: &str) -> Result<String, PackageError> {
    for (name, attributes) in tag_spans(xml) {
        if !name.eq_ignore_ascii_case("rootfile") {
            continue;
        }
        if let Some(path) = attribute(attributes, "full-path") {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_owned());
            }
        }
    }
    Err(PackageError::MissingRootFile)
}

/// Parses the OPF package: metadata, manifest, and spine.
///
/// # Examples
///
/// ```
/// use booktrans::epubpkg::parse_package;
///
/// let opf = r#"<package><metadata><dc:title>Book</dc:title><dc:language>en</dc:language></metadata>
/// <manifest><item id="c1" href="ch01.xhtml" media-type="application/xhtml+xml"/></manifest>
/// <spine><itemref idref="c1"/></spine></package>"#;
///
/// let package = parse_package(opf);
/// assert_eq!(package.title.as_deref(), Some("Book"));
/// assert_eq!(package.spine, ["c1"]);
/// ```
#[must_use]
pub fn parse_package(xml: &str) -> Package {
    let mut items = Vec::new();
    let mut spine = Vec::new();

    for (name, attributes) in tag_spans(xml) {
        if name.eq_ignore_ascii_case("item") {
            let id = attribute(attributes, "id").unwrap_or_default().trim();
            let href = attribute(attributes, "href").unwrap_or_default().trim();
            if id.is_empty() || href.is_empty() {
                continue;
            }
            items.push(ManifestItem {
                id: id.to_owned(),
                href: href.to_owned(),
                media_type: attribute(attributes, "media-type")
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                properties: attribute(attributes, "properties")
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            });
        } else if name.eq_ignore_ascii_case("itemref") {
            if let Some(idref) = attribute(attributes, "idref") {
                let trimmed = idref.trim();
                if !trimmed.is_empty() {
                    spine.push(trimmed.to_owned());
                }
            }
        }
    }

    Package {
        title: element_text(xml, "dc:title"),
        language: element_text(xml, "dc:language"),
        items,
        spine,
    }
}

/// Returns manifest items in spine order, skipping ids the manifest lacks.
///
/// # Examples
///
/// ```
/// use booktrans::epubpkg::{parse_package, spine_items};
///
/// let opf = r#"<package><manifest>
/// <item id="c2" href="ch02.xhtml" media-type="application/xhtml+xml"/>
/// <item id="c1" href="ch01.xhtml" media-type="application/xhtml+xml"/>
/// </manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#;
///
/// let package = parse_package(opf);
/// let hrefs: Vec<&str> = spine_items(&package).iter().map(|item| item.href.as_str()).collect();
/// assert_eq!(hrefs, ["ch01.xhtml", "ch02.xhtml"]);
/// ```
#[must_use]
pub fn spine_items(package: &Package) -> Vec<&ManifestItem> {
    package
        .spine
        .iter()
        .filter_map(|idref| package.items.iter().find(|item| item.id == *idref))
        .collect()
}

/// Returns `true` for documents the scanner can read.
///
/// # Examples
///
/// ```
/// use booktrans::epubpkg::{is_xhtml, ManifestItem};
///
/// let item = ManifestItem {
///     id: String::from("c1"),
///     href: String::from("ch01.xhtml"),
///     media_type: String::from("application/xhtml+xml"),
///     properties: String::new(),
/// };
/// assert!(is_xhtml(&item));
/// ```
#[must_use]
pub fn is_xhtml(item: &ManifestItem) -> bool {
    let media_type = item.media_type.to_ascii_lowercase();
    if media_type.contains("xhtml") || media_type.contains("html") {
        return true;
    }
    let href = item.href.to_ascii_lowercase();
    let href = href.split(['?', '#']).next().unwrap_or_default();
    std::path::Path::new(href)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| {
            ["xhtml", "html", "htm"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Returns `true` for cover, title page, copyright, table of contents, and
/// colophon documents.
///
/// The check is name-based because EPUB 3 does not mark every front-matter
/// document: only the navigation document carries `properties="nav"`.
///
/// # Examples
///
/// ```
/// use booktrans::epubpkg::{is_frontmatter, ManifestItem};
///
/// let item = ManifestItem {
///     id: String::from("t1"),
///     href: String::from("titlepage01.xhtml"),
///     media_type: String::from("application/xhtml+xml"),
///     properties: String::new(),
/// };
/// assert!(is_frontmatter(&item));
/// ```
#[must_use]
pub fn is_frontmatter(item: &ManifestItem) -> bool {
    const MARKERS: [&str; 6] = ["cover", "titlepage", "copyright", "colophon", "toc", "nav"];
    if item
        .properties
        .split_whitespace()
        .any(|token| token.eq_ignore_ascii_case("nav"))
    {
        return true;
    }
    let href = item.href.to_ascii_lowercase();
    MARKERS.iter().any(|marker| href.contains(marker))
}

/// Resolves a manifest href against the directory of the OPF file.
///
/// `..` segments are folded and empty segments are dropped, so
/// `resolve_href("OEBPS/text", "../images/x.png")` gives `OEBPS/images/x.png`.
/// Percent-encoded hrefs are returned as written.
///
/// # Examples
///
/// ```
/// use booktrans::epubpkg::resolve_href;
///
/// assert_eq!(resolve_href("OEBPS", "ch01.xhtml"), "OEBPS/ch01.xhtml");
/// assert_eq!(resolve_href("OEBPS/text", "../ch01.xhtml"), "OEBPS/ch01.xhtml");
/// assert_eq!(resolve_href("", "ch01.xhtml"), "ch01.xhtml");
/// ```
#[must_use]
pub fn resolve_href(base_dir: &str, href: &str) -> String {
    let combined = if base_dir.is_empty() {
        href.to_owned()
    } else if href.starts_with('/') {
        href.trim_start_matches('/').to_owned()
    } else {
        format!("{}/{}", base_dir.trim_end_matches('/'), href)
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in combined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Returns the directory part of a path, or an empty string.
///
/// # Examples
///
/// ```
/// use booktrans::epubpkg::directory_of;
///
/// assert_eq!(directory_of("OEBPS/content.opf"), "OEBPS");
/// assert_eq!(directory_of("content.opf"), "");
/// ```
#[must_use]
pub fn directory_of(path: &str) -> String {
    match path.rfind('/') {
        Some(index) => path[..index].to_owned(),
        None => String::new(),
    }
}

/// Failure of [`container_rootfile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackageError {
    /// `container.xml` has no usable `rootfile` element.
    MissingRootFile,
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingRootFile => f.write_str("epub container has no rootfile path"),
        }
    }
}

impl Error for PackageError {}

/// Returns `(name, attributes)` for every opening tag in `xml`.
fn tag_spans(xml: &str) -> Vec<(&str, &str)> {
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    while let Some(relative) = xml[cursor..].find('<') {
        let open = cursor + relative;
        if xml[open..].starts_with("<!--") {
            match xml[open..].find("-->") {
                Some(end) => cursor = open + end + 3,
                None => break,
            }
            continue;
        }
        let Some(relative_end) = xml[open..].find('>') else {
            break;
        };
        let close = open + relative_end;
        let raw = &xml[open + 1..close];
        cursor = close + 1;
        if raw.starts_with('!') || raw.starts_with('?') || raw.starts_with('/') {
            continue;
        }
        let body = raw.strip_suffix('/').unwrap_or(raw).trim();
        let end = body.find(char::is_whitespace).unwrap_or(body.len());
        let name = &body[..end];
        if name.is_empty() {
            continue;
        }
        spans.push((name, body[end..].trim()));
    }
    spans
}

/// Returns the text content of the first element named `name`.
fn element_text(xml: &str, name: &str) -> Option<String> {
    let mut cursor = 0_usize;
    while let Some(relative) = xml[cursor..].find('<') {
        let open = cursor + relative;
        let after = &xml[open + 1..];
        if after.starts_with('/') {
            cursor = open + 1;
            continue;
        }
        let relative_end = after.find('>')?;
        let body = after[..relative_end].trim();
        let end = body.find(char::is_whitespace).unwrap_or(body.len());
        let tag_name = &body[..end];
        let content_start = open + 1 + relative_end + 1;
        if !tag_name.eq_ignore_ascii_case(name) {
            cursor = content_start;
            continue;
        }
        let rest = &xml[content_start..];
        let content_end = rest.find("</")?;
        let text = crate::xhtml::decode_entities(rest[..content_end].trim());
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        return Some(text.to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTAINER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles>
<rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

    const PACKAGE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata><dc:title id="pub-title">Programming Rust</dc:title><dc:language>en</dc:language></metadata>
<manifest>
<item id="cover" href="cover.xhtml" media-type="application/xhtml+xml"/>
<item id="nav" href="toc01.html" media-type="application/xhtml+xml" properties="nav"/>
<item id="chapter-id1" href="ch01.xhtml" media-type="application/xhtml+xml"/>
<item id="chapter-id15" href="ch02.xhtml" media-type="application/xhtml+xml"/>
<item id="css" href="epub.css" media-type="text/css"/>
</manifest>
<spine toc="toc.ncx"><itemref idref="cover"/><itemref idref="nav"/>
<itemref idref="chapter-id1"/><itemref idref="chapter-id15"/></spine></package>"#;

    fn item(href: &str, media_type: &str, properties: &str) -> ManifestItem {
        ManifestItem {
            id: String::from("id"),
            href: String::from(href),
            media_type: String::from(media_type),
            properties: String::from(properties),
        }
    }

    #[test]
    fn container_points_at_the_package() {
        // Arrange
        let xml = CONTAINER;

        // Act
        let path = container_rootfile(xml);

        // Assert
        assert_eq!(path.ok(), Some("OEBPS/content.opf".to_owned()));
    }

    #[test]
    fn container_without_rootfile_is_rejected() {
        // Arrange
        let xml = "<container><rootfiles/></container>";

        // Act
        let error = container_rootfile(xml).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("epub container has no rootfile path".to_owned())
        );
    }

    #[test]
    fn package_metadata_spine_and_manifest_are_parsed() {
        // Arrange
        let xml = PACKAGE;

        // Act
        let package = parse_package(xml);

        // Assert
        assert_eq!(package.title.as_deref(), Some("Programming Rust"));
        assert_eq!(package.language.as_deref(), Some("en"));
        assert_eq!(
            package.spine,
            ["cover", "nav", "chapter-id1", "chapter-id15"]
        );
        assert_eq!(package.items.len(), 5);
        assert_eq!(package.items[2].href, "ch01.xhtml");
    }

    #[test]
    fn spine_order_wins_over_manifest_order() {
        // Arrange
        let package = parse_package(PACKAGE);

        // Act
        let hrefs: Vec<&str> = spine_items(&package)
            .iter()
            .map(|item| item.href.as_str())
            .collect();

        // Assert
        assert_eq!(
            hrefs,
            ["cover.xhtml", "toc01.html", "ch01.xhtml", "ch02.xhtml"]
        );
    }

    #[test]
    fn spine_entry_without_manifest_item_is_skipped() {
        // Arrange
        let xml = r#"<package><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="a"/><itemref idref="missing"/></spine></package>"#;

        // Act
        let package = parse_package(xml);
        let hrefs: Vec<&str> = spine_items(&package)
            .iter()
            .map(|item| item.href.as_str())
            .collect();

        // Assert
        assert_eq!(hrefs, ["a.xhtml"]);
    }

    #[test]
    fn css_is_not_xhtml() {
        // Arrange
        let stylesheet = item("epub.css", "text/css", "");
        let document = item("ch01.xhtml", "application/xhtml+xml", "");

        // Act + Assert
        assert!(!is_xhtml(&stylesheet));
        assert!(is_xhtml(&document));
    }

    #[test]
    fn frontmatter_is_recognised_by_name_and_properties() {
        // Arrange
        let candidates = [
            item("cover.xhtml", "application/xhtml+xml", ""),
            item("titlepage01.xhtml", "application/xhtml+xml", ""),
            item("copyright-page01.xhtml", "application/xhtml+xml", ""),
            item("toc01.html", "application/xhtml+xml", "nav"),
            item("colophon01.xhtml", "application/xhtml+xml", ""),
            item("ch01.xhtml", "application/xhtml+xml", ""),
            item("preface01.xhtml", "application/xhtml+xml", ""),
        ];

        // Act
        let flags: Vec<bool> = candidates.iter().map(is_frontmatter).collect();

        // Assert
        assert_eq!(flags, [true, true, true, true, true, false, false]);
    }

    #[test]
    fn href_resolution_joins_and_folds_segments() {
        // Arrange
        let cases = [
            ("OEBPS", "ch01.xhtml", "OEBPS/ch01.xhtml"),
            ("OEBPS", "assets/pic.png", "OEBPS/assets/pic.png"),
            ("OEBPS/text", "../ch01.xhtml", "OEBPS/ch01.xhtml"),
            ("", "ch01.xhtml", "ch01.xhtml"),
            ("OEBPS/", "ch01.xhtml", "OEBPS/ch01.xhtml"),
            ("OEBPS", "./ch01.xhtml", "OEBPS/ch01.xhtml"),
        ];

        // Act
        let resolved: Vec<String> = cases
            .iter()
            .map(|(base, href, _)| resolve_href(base, href))
            .collect();

        // Assert
        let expected: Vec<String> = cases
            .iter()
            .map(|(_, _, want)| (*want).to_owned())
            .collect();
        assert_eq!(resolved, expected);
    }

    #[test]
    fn directory_of_strips_the_file_name() {
        // Arrange
        let paths = ["OEBPS/content.opf", "content.opf", "a/b/c.opf"];

        // Act
        let directories: Vec<String> = paths.iter().map(|path| directory_of(path)).collect();

        // Assert
        assert_eq!(directories, ["OEBPS", "", "a/b"]);
    }
}
