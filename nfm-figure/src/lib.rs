//! Figures for styled documents: SVG, drawn in the colors of the page it is
//! on, and PNG, JPEG, GIF and WebP pictures.
//!
//! An SVG that is written for a page can leave its look to the page. It has
//! the page's colors as the CSS variables `--bg`, `--panel`, `--line`,
//! `--text`, `--muted`, `--a`, `--b`, `--c` and `--warn`, the classes of
//! `diagram.css`, an arrowhead as `url(#arrow)`, and text in the page's
//! color. One that uses none of these is drawn as it is written.
//!
//! What is drawn can be anyone's. It loads nothing: no file, no address.
use nfm_egui::egui::{self, Color32};
use nfm_egui::figure::{Drawing, Figure};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use usvg::roxmltree;

/// The colors a page's diagrams are drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Colors {
    pub background: Color32,
    /// Behind a part of a diagram.
    pub panel: Color32,
    /// Around a part, and between parts.
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// Three to tell things apart by, and one for what is wrong.
    pub a: Color32,
    pub b: Color32,
    pub c: Color32,
    pub warn: Color32,
}
impl Default for Colors {
    fn default() -> Self {
        Self {
            background: Color32::from_rgb(0x1d, 0x20, 0x21),
            panel: Color32::from_rgb(0x32, 0x30, 0x2f),
            line: Color32::from_rgb(0x66, 0x5c, 0x54),
            text: Color32::from_rgb(0xeb, 0xdb, 0xb2),
            muted: Color32::from_rgb(0xa8, 0x99, 0x84),
            a: Color32::from_rgb(0x83, 0xa5, 0x98),
            b: Color32::from_rgb(0xb8, 0xbb, 0x26),
            c: Color32::from_rgb(0xfa, 0xbd, 0x2f),
            warn: Color32::from_rgb(0xfb, 0x49, 0x34),
        }
    }
}
impl Colors {
    fn named(&self, name: &str) -> Option<Color32> {
        Some(match name {
            "bg" => self.background,
            "panel" => self.panel,
            "line" => self.line,
            "text" | "fg" => self.text,
            "muted" => self.muted,
            "a" | "accent" => self.a,
            "b" => self.b,
            "c" => self.c,
            "warn" => self.warn,
            _ => return None,
        })
    }
}
fn hex(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

/// The look a diagram can leave to its page.
const SHEET: &str = include_str!("diagram.css");
/// The classes `SHEET` has a look for.
const CLASSES: [&str; 7] = ["box", "group", "name", "note", "edge", "on-edge", "life"];
const ARROW: &str = r##"<defs><marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="context-stroke"/></marker></defs>"##;
const SVG: &str = "http://www.w3.org/2000/svg";
/// The most bytes of an SVG, and of any other picture.
const MOST_SVG: usize = 8 * 1024 * 1024;
const MOST_BYTES: usize = 32 * 1024 * 1024;

/// The figures there are, by what they were made from: a page that is laid
/// out again, as its text grows, has the figure it had, already drawn.
static MADE: OnceLock<Mutex<HashMap<(String, Colors), Weak<Figure>>>> = OnceLock::new();

/// `source` as a figure in `colors`, or why it is none. `description` is for
/// a search to find it by, and is seen where it is not drawn; without one, what
/// the SVG says of itself.
pub fn svg(source: &str, description: &str, colors: &Colors) -> Result<Arc<Figure>, String> {
    if source.len() > MOST_SVG {
        return Err(format!("an SVG is no more than {} MiB", MOST_SVG >> 20));
    }
    let made = MADE.get_or_init(Mutex::default);
    let mut made = made.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let key = (source.to_owned(), *colors);
    if let Some(figure) = made.get(&key).and_then(Weak::upgrade)
        && (description.is_empty() || figure.description() == description)
    {
        return Ok(figure);
    }
    made.retain(|_, figure| figure.strong_count() > 0);
    let drawing = Svg::new(source, colors)?;
    let description = [description, &drawing.says, "a diagram"];
    let description = description.into_iter().find(|text| !text.is_empty()).unwrap_or_default().to_owned();
    let figure = Figure::new(drawing.size, description, source, drawing);
    made.insert(key, Arc::downgrade(&figure));
    Ok(figure)
}

/// The picture `bytes`, of a file whose name ends with `name`, as a figure.
/// `source` is what copying it gives, unless it is an SVG, whose text that
/// is.
pub fn picture(
    bytes: &[u8],
    name: &str,
    description: &str,
    source: &str,
    colors: &Colors,
) -> Result<Arc<Figure>, String> {
    if name.to_ascii_lowercase().ends_with(".svg") {
        let text = std::str::from_utf8(bytes).map_err(|_| "the SVG is not UTF-8")?;
        return svg(text.trim_start_matches('\u{feff}'), description, colors);
    }
    if bytes.len() > MOST_BYTES {
        return Err(format!(
            "a picture is no more than {} MiB",
            MOST_BYTES >> 20
        ));
    }
    let raster = Raster(bytes.to_vec());
    let (width, height) = raster
        .reader()?
        .into_dimensions()
        .map_err(|error| error.to_string())?;
    if width == 0 || height == 0 {
        return Err("the picture is empty".into());
    }
    let size = egui::vec2(width as f32, height as f32);
    Ok(Figure::new(size, description, source, raster))
}

struct Svg {
    /// Ready to be drawn: its variables and defaults are written into it.
    text: String,
    sheet: Option<String>,
    size: egui::Vec2,
    /// What it says it shows.
    says: String,
}
impl Svg {
    fn new(source: &str, colors: &Colors) -> Result<Self, String> {
        let mut text = source.trim().to_owned();
        // A document type that declares nothing, as Graphviz writes, says
        // nothing. One that declares something is refused: see `parse`.
        if let Some(at) = text.find("<!DOCTYPE")
            && let Some(end) = text[at..].find(['>', '['])
            && text[at + end..].starts_with('>')
        {
            text.replace_range(at..at + end + 1, "");
        }
        // One written as it is in a page of HTML has no namespace.
        if !text.contains(SVG) {
            insert_in_root(&mut text, &format!(" xmlns=\"{SVG}\""));
        }
        if text.contains("xlink:") && !text.contains("xmlns:xlink") {
            insert_in_root(&mut text, " xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
        }
        let (size, says, wants_look, blanks, arrow) = {
            let document = parse(&text)?;
            let root = document.root_element();
            if root.tag_name().name() != "svg" {
                return Err(format!("it is <{}>, not <svg>", root.tag_name().name()));
            }
            let says = root.attribute("aria-label").map(str::to_owned).or_else(|| {
                let title = root
                    .children()
                    .find(|node| node.has_tag_name((SVG, "title")))?;
                Some(title.text()?.to_owned())
            });
            let says = says.unwrap_or_default();
            let ids: Vec<&str> = document
                .descendants()
                .filter_map(|n| n.attribute("id"))
                .collect();
            let arrow = text.contains("url(#arrow)") && !ids.contains(&"arrow");
            let classed = document
                .descendants()
                .filter_map(|node| node.attribute("class"))
                .any(|class| class.split_whitespace().any(|name| CLASSES.contains(&name)));
            let wants_look = classed || arrow || text.contains("var(--");
            // Where text with no color of its own is told the page's.
            let blanks: Vec<usize> = document
                .descendants()
                .filter(|node| wants_look && node.has_tag_name((SVG, "text")))
                .filter(|node| {
                    !node.ancestors().any(|at| {
                        at.has_attribute("fill")
                            || at
                                .attribute("style")
                                .is_some_and(|style| style.contains("fill"))
                    })
                })
                .map(|node| node.range().start + "<text".len())
                .collect();
            (
                size_of(&root)?,
                says.split_whitespace().collect::<Vec<_>>().join(" "),
                wants_look,
                blanks,
                arrow,
            )
        };
        for at in blanks.into_iter().rev() {
            // A prefix, as in `<svg:text`, is left alone: it is rare.
            if text[..at].ends_with("<text") {
                text.insert_str(at, &format!(" fill=\"{}\"", hex(colors.text)));
            }
        }
        if arrow {
            insert_after_root(&mut text, ARROW);
        }
        let own = declared(&text);
        let sheet = wants_look.then(|| with_colors(SHEET, colors, &own));
        if text.contains("var(") {
            text = with_colors(&text, colors, &own);
        }
        // `currentColor` is the page's text, unless the SVG says otherwise.
        if text.contains("currentColor") && !text.contains(" color=") {
            insert_in_root(&mut text, &format!(" color=\"{}\"", hex(colors.text)));
        }
        parse(&text)?;
        Ok(Self {
            text,
            sheet,
            size,
            says,
        })
    }
}

/// Where the `<svg` of `text` is, past the prolog and any comment.
fn root_at(text: &str) -> Option<usize> {
    let mut from = 0;
    loop {
        let at = from + text[from..].find('<')?;
        let rest = &text[at..];
        if rest.starts_with("<!--") {
            from = at + rest.find("-->")? + 3;
        } else if rest.starts_with("<?") || rest.starts_with("<!") {
            from = at + rest.find('>')? + 1;
        } else {
            return rest.starts_with("<svg").then_some(at);
        }
    }
}
fn insert_in_root(text: &mut String, attribute: &str) {
    if let Some(at) = root_at(text) {
        text.insert_str(at + "<svg".len(), attribute);
    }
}
/// Puts `element` first in the root, if it has anything in it.
fn insert_after_root(text: &mut String, element: &str) {
    let Some(at) = root_at(text) else { return };
    let mut quote = None;
    for (offset, c) in text[at..].char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            (None, '>') => {
                if !text[at..at + offset].ends_with('/') {
                    text.insert_str(at + offset + 1, element);
                }
                return;
            }
            _ => {}
        }
    }
}

/// No DTD: an entity can stand for far more than was sent.
fn parse(text: &str) -> Result<roxmltree::Document<'_>, String> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(text, options).map_err(|error| error.to_string())
}

/// How large the SVG says it is, in points: its width and height, or for
/// what it does not say, or says as a part of what it is in, its view box.
fn size_of(root: &roxmltree::Node) -> Result<egui::Vec2, String> {
    let length = |name| -> Option<f32> {
        let value = root.attribute(name)?.trim();
        let number: f32 = value
            .strip_suffix("px")
            .unwrap_or(value)
            .trim()
            .parse()
            .ok()?;
        (number.is_finite() && number > 0.0).then_some(number)
    };
    let view: Vec<f32> = root
        .attribute("viewBox")
        .unwrap_or_default()
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|part| part.parse().ok())
        .collect();
    let view = match view[..] {
        [_, _, width, height] if width > 0.0 && height > 0.0 => Some(egui::vec2(width, height)),
        _ => None,
    };
    let size = match (length("width"), length("height"), view) {
        (Some(width), Some(height), _) => egui::vec2(width, height),
        (Some(width), None, Some(view)) => view * (width / view.x),
        (None, Some(height), Some(view)) => view * (height / view.y),
        (None, None, Some(view)) => view,
        _ => return Err("the SVG says no size: give it a viewBox".into()),
    };
    if size.is_finite() && size.max_elem() <= 100_000.0 && size.min_elem() >= 0.01 {
        Ok(size)
    } else {
        Err("the SVG is too large or too small to show".into())
    }
}

/// The variables `text` gives a value to itself, which it then has.
fn declared(text: &str) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let mut rest = text;
    while let Some(at) = rest.find("--") {
        let before = rest[..at].chars().next_back();
        rest = &rest[at + 2..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        let starts =
            before.is_none_or(|c| c.is_whitespace() || matches!(c, '{' | ';' | '"' | '\''));
        if let Some(value) = after
            .trim_start()
            .strip_prefix(':')
            .filter(|_| starts && end > 0)
        {
            let to = value
                .find([';', '}', '"', '\'', '<'])
                .unwrap_or(value.len());
            found.insert(name.to_owned(), value[..to].trim().to_owned());
        }
        rest = after;
    }
    found
}

/// `text` with what each `var(--name)` stands for in its place: the SVG's
/// own value, then the page's color, then what the `var` falls back to.
fn with_colors(text: &str, colors: &Colors, own: &HashMap<String, String>) -> String {
    // A value can name another: as deep as anyone writes, and then no more.
    let mut text = text.to_owned();
    for _ in 0..4 {
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        let mut changed = false;
        while let Some(at) = rest.find("var(") {
            out.push_str(&rest[..at]);
            let inside = &rest[at + 4..];
            let mut depth = 1;
            let end = inside.find(|c| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth == 0
            });
            let Some(end) = end else {
                out.push_str(&rest[at..]);
                rest = "";
                break;
            };
            let (name, fallback) = match inside[..end].split_once(',') {
                Some((name, fallback)) => (name, Some(fallback.trim())),
                None => (&inside[..end], None),
            };
            let name = name.trim().trim_start_matches("--");
            let value = own
                .get(name)
                .cloned()
                .or_else(|| colors.named(name).map(hex))
                .or_else(|| fallback.map(str::to_owned));
            // A name no one gave a value: seen, rather than gone.
            out.push_str(&value.unwrap_or_else(|| hex(colors.text)));
            changed = true;
            rest = &inside[end + 1..];
            if out.len() > MOST_SVG * 2 {
                return out;
            }
        }
        out.push_str(rest);
        text = out;
        if !changed {
            break;
        }
    }
    text
}

/// The machine's fonts, found the first time an SVG is drawn, and the family
/// of text that names none it has.
fn fonts() -> &'static (Arc<usvg::fontdb::Database>, String) {
    static FONTS: OnceLock<(Arc<usvg::fontdb::Database>, String)> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        let has = |name: &str| {
            fonts
                .faces()
                .any(|face| face.families.iter().any(|(family, _)| family == name))
        };
        let first = |names: &[&str]| {
            names
                .iter()
                .find(|name| has(name))
                .map(|name| (*name).to_owned())
        };
        let plain = first(&[
            "Segoe UI",
            "Helvetica Neue",
            "Helvetica",
            "Inter",
            "Noto Sans",
            "DejaVu Sans",
            "Liberation Sans",
            "Arial",
        ]);
        let code = first(&[
            "Cascadia Mono",
            "Consolas",
            "Menlo",
            "DejaVu Sans Mono",
            "Noto Sans Mono",
            "Liberation Mono",
            "Courier New",
        ]);
        let plain = plain.unwrap_or_else(|| "Arial".into());
        fonts.set_sans_serif_family(&plain);
        // What text falls back to that names no font there is.
        fonts.set_serif_family(&plain);
        if let Some(code) = code {
            fonts.set_monospace_family(code);
        }
        (Arc::new(fonts), plain)
    })
}

impl Drawing for Svg {
    fn draw(&self, [width, height]: [usize; 2]) -> Result<Vec<u8>, String> {
        let (fontdb, family) = fonts();
        let options = usvg::Options {
            fontdb: fontdb.clone(),
            font_family: family.clone(),
            style_sheet: self.sheet.clone(),
            default_size: usvg::Size::from_wh(self.size.x, self.size.y).ok_or("it has no size")?,
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                // A file, which is the machine's it is drawn on, or an address.
                resolve_string: Box::new(|_, _| None),
            },
            ..Default::default()
        };
        let document = parse(&self.text)?;
        let tree =
            usvg::Tree::from_xmltree(&document, &options).map_err(|error| error.to_string())?;
        let mut pixels =
            tiny_skia::Pixmap::new(width as u32, height as u32).ok_or("it is too large to draw")?;
        let size = tree.size();
        let scale = tiny_skia::Transform::from_scale(
            width as f32 / size.width(),
            height as f32 / size.height(),
        );
        resvg::render(&tree, scale, &mut pixels.as_mut());
        Ok(pixels.take_demultiplied())
    }
}

/// A picture of pixels, as its file has it.
struct Raster(Vec<u8>);
impl Raster {
    fn reader(&self) -> Result<image::ImageReader<std::io::Cursor<&[u8]>>, String> {
        let bytes = std::io::Cursor::new(self.0.as_slice());
        let mut reader = image::ImageReader::new(bytes)
            .with_guessed_format()
            .map_err(|error| error.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(20_000);
        limits.max_image_height = Some(20_000);
        reader.limits(limits);
        Ok(reader)
    }
}
impl Drawing for Raster {
    fn draw(&self, [width, height]: [usize; 2]) -> Result<Vec<u8>, String> {
        let picture = self.reader()?.decode().map_err(|error| error.to_string())?;
        let picture = if (picture.width(), picture.height()) == (width as u32, height as u32) {
            picture
        } else {
            picture.resize_exact(
                width as u32,
                height as u32,
                image::imageops::FilterType::Triangle,
            )
        };
        Ok(picture.into_rgba8().into_raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> Colors {
        Colors {
            text: Color32::from_rgb(1, 2, 3),
            a: Color32::from_rgb(10, 20, 30),
            panel: Color32::from_rgb(200, 0, 0),
            ..Colors::default()
        }
    }
    fn at(source: &str, size: [usize; 2], point: [usize; 2]) -> Color32 {
        let rgba = Svg::new(source, &colors()).unwrap().draw(size).unwrap();
        let [r, g, b, a] = *rgba.as_chunks().0.get(point[1] * size[0] + point[0]).unwrap();
        Color32::from_rgba_unmultiplied(r, g, b, a)
    }

    #[test]
    fn a_diagram_has_the_pages_colors_by_variable_and_by_class() {
        let one =
            r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="var(--a)"/></svg>"#;
        assert_eq!(at(one, [20, 20], [10, 10]), Color32::from_rgb(10, 20, 30));
        // The page's look, for a part that names only what it is.
        let two = r#"<svg viewBox="0 0 10 10"><rect class="box" width="10" height="10"/></svg>"#;
        assert_eq!(at(two, [20, 20], [10, 10]), Color32::from_rgb(200, 0, 0));
        // What it says itself stands, and a fallback is for a name no one has.
        let own = r#"<svg viewBox="0 0 10 10"><style>svg { --a: #00ff00 }</style><rect width="10" height="10" fill="var(--a)"/></svg>"#;
        assert_eq!(at(own, [20, 20], [10, 10]), Color32::from_rgb(0, 255, 0));
        let other = r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="var(--x, rgb(0, 0, 255))"/></svg>"#;
        assert_eq!(at(other, [20, 20], [10, 10]), Color32::from_rgb(0, 0, 255));
    }

    #[test]
    fn text_with_no_color_has_the_pages_only_in_a_diagram_drawn_for_one() {
        let ours = Svg::new(r#"<svg viewBox="0 0 9 9"><text class="name" x="1">a</text><g fill="red"><text>b</text></g></svg>"#, &colors()).unwrap();
        assert_eq!(ours.text.matches("fill=\"#010203\"").count(), 1);
        let theirs =
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><text>a</text></svg>"#;
        let drawn = Svg::new(theirs, &colors()).unwrap();
        assert_eq!((drawn.text.as_str(), drawn.sheet), (theirs, None));
    }

    #[test]
    fn an_arrowhead_is_there_to_be_named_unless_there_is_one() {
        let named =
            r##"<svg viewBox="0 0 9 9"><path d="M0 0L9 9" marker-end="url(#arrow)"/></svg>"##;
        assert!(
            Svg::new(named, &colors())
                .unwrap()
                .text
                .contains("<marker id=\"arrow\"")
        );
        let own = r##"<svg viewBox="0 0 9 9"><marker id="arrow"/><path marker-end="url(#arrow)"/></svg>"##;
        assert_eq!(
            Svg::new(own, &colors())
                .unwrap()
                .text
                .matches("<marker")
                .count(),
            1
        );
    }

    #[test]
    fn a_size_is_the_width_and_height_or_the_view_box() {
        let size = |attributes: &str| {
            Svg::new(&format!("<svg {attributes}/>"), &colors()).map(|svg| svg.size)
        };
        assert_eq!(
            size(r#"width="30px" height="20""#),
            Ok(egui::vec2(30.0, 20.0))
        );
        assert_eq!(
            size(r#"viewBox="0,0 720 160" width="100%""#),
            Ok(egui::vec2(720.0, 160.0))
        );
        assert_eq!(
            size(r#"viewBox="0 0 720 160" width="360""#),
            Ok(egui::vec2(360.0, 80.0))
        );
        assert!(size("").unwrap_err().contains("viewBox"));
        assert!(size(r#"width="1e9" height="1""#).is_err());
    }

    #[test]
    fn what_is_no_svg_or_would_load_or_grow_is_refused() {
        let error = |source: &str| Svg::new(source, &colors()).err();
        assert!(error("<p>hello</p>").unwrap().contains("not <svg>"));
        assert!(error("<svg viewBox='0 0 1 1'>").is_some());
        assert!(
            error("<!DOCTYPE svg [<!ENTITY a \"b\">]><svg viewBox='0 0 1 1'>&a;</svg>").is_some()
        );
        // One that declares nothing is only a line more.
        let plain = "<?xml version=\"1.0\"?>\n<!DOCTYPE svg PUBLIC \"a\"\n \"b.dtd\">\n<!-- x --><svg viewBox='0 0 1 1'/>";
        assert_eq!(error(plain), None);
        // A link to a file of this machine is not followed.
        let file = std::env::temp_dir().join(format!("nfm-figure-{}.svg", std::process::id()));
        std::fs::write(&file, "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1 1'><rect width='1' height='1' fill='red'/></svg>").unwrap();
        let link = format!(
            "<svg viewBox='0 0 10 10'><image href='{}' width='10' height='10'/></svg>",
            file.display()
        );
        let drawn = at(&link, [10, 10], [5, 5]);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(drawn, Color32::TRANSPARENT);
    }

    #[test]
    fn the_same_source_is_one_figure_while_a_page_has_it() {
        let source = r#"<svg viewBox="0 0 7 7" aria-label="A  small
            thing"/>"#;
        let first = svg(source, "", &colors()).unwrap();
        assert_eq!(
            (first.description(), first.source()),
            ("A small thing", source)
        );
        assert!(Arc::ptr_eq(&first, &svg(source, "", &colors()).unwrap()));
        assert!(!Arc::ptr_eq(
            &first,
            &svg(source, "", &Colors::default()).unwrap()
        ));
    }

    /// What is half seen has the colors it was drawn with.
    #[test]
    fn colors_are_not_multiplied_by_the_alpha() {
        let half = r##"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="#ff8040" fill-opacity="0.5"/></svg>"##;
        let rgba = Svg::new(half, &colors()).unwrap().draw([4, 4]).unwrap();
        for (is, wanted) in rgba[..4].iter().zip([255u8, 128, 64, 128]) {
            assert!(is.abs_diff(wanted) <= 1, "{:?}", &rgba[..4]);
        }
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 2, image::Rgba([200, 100, 50, 80]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(Raster(png).draw([4, 2]).unwrap()[..4], [200, 100, 50, 80]);
    }

    #[test]
    fn a_picture_of_pixels_is_drawn_at_the_size_asked_for() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 2, image::Rgba([9, 8, 7, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let figure = picture(&png, "a.png", "said", "![said](a.png)", &colors()).unwrap();
        assert_eq!(
            (figure.size(), figure.source()),
            (egui::vec2(4.0, 2.0), "![said](a.png)")
        );
        let drawn = Raster(png).draw([8, 4]).unwrap();
        assert_eq!(
            (drawn.len(), &drawn[9 * 4..][..4]),
            (8 * 4 * 4, &[9, 8, 7, 255][..])
        );
        assert!(picture(b"no picture", "a.png", "", "", &colors()).is_err());
    }
}
