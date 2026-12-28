//! Figures: SVG, drawn in the colors of the page it is on, and PNG, JPEG, GIF and WebP
//! pictures. Who lays a page out makes them, and who draws it their pixels, which can be
//! another program: a figure is all that this takes.
//!
//! An SVG that is written for a page can leave its look to the page. It has
//! the page's colors as the CSS variables `--bg`, `--panel`, `--line`,
//! `--text`, `--muted`, `--a`, `--b`, `--c` and `--warn`, the classes of
//! `diagram.css`, an arrowhead as `url(#arrow)`, and text in the page's
//! color. One that uses none of these is drawn as it is written.
//!
//! What is drawn can be anyone's. It loads nothing: no file, no address, and no picture in
//! an SVG. How much memory and time an SVG takes to draw is not known before: one can be made
//! that takes far too much, and who draws it has to live with that.
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use usvg::roxmltree;

/// Red, green and blue.
pub type Rgb = [u8; 3];

/// The colors a page's diagrams are drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Colors {
    pub background: Rgb,
    /// Behind a part of a diagram.
    pub panel: Rgb,
    /// Around a part, and between parts.
    pub line: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    /// Three to tell things apart by, and one for what is wrong.
    pub a: Rgb,
    pub b: Rgb,
    pub c: Rgb,
    pub warn: Rgb,
}
impl Default for Colors {
    fn default() -> Self {
        Self {
            background: [0x1d, 0x20, 0x21],
            panel: [0x32, 0x30, 0x2f],
            line: [0x66, 0x5c, 0x54],
            text: [0xeb, 0xdb, 0xb2],
            muted: [0xa8, 0x99, 0x84],
            a: [0x83, 0xa5, 0x98],
            b: [0xb8, 0xbb, 0x26],
            c: [0xfa, 0xbd, 0x2f],
            warn: [0xfb, 0x49, 0x34],
        }
    }
}
impl Colors {
    fn named(&self, name: &str) -> Option<Rgb> {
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
fn hex([red, green, blue]: Rgb) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// The look a diagram can leave to its page.
const SHEET: &str = include_str!("diagram.css");
/// What nothing in an SVG overrides: a filter can take any time and memory, so what has one
/// is drawn without it. Often it is only a shadow.
const UNFILTERED: &str = "* { filter: none !important; }";
/// The classes `SHEET` has a look for.
const CLASSES: [&str; 7] = ["box", "group", "name", "note", "edge", "on-edge", "life"];
const ARROW: &str = r##"<defs><marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="context-stroke"/></marker></defs>"##;
const SVG: &str = "http://www.w3.org/2000/svg";
/// The most bytes of an SVG, and of any other picture.
const MOST_SVG: usize = 2 * 1024 * 1024;
const MOST_BYTES: usize = 32 * 1024 * 1024;
/// How deep an element can be in others.
const DEEPEST: usize = 128;
/// The most bytes of a variable's value.
const LONGEST_VALUE: usize = 256;

/// Something to draw, as it can be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    /// How large it says that it is, in points or its own pixels.
    pub size: [f32; 2],
    drawn: Drawn,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Drawn {
    /// Ready to be drawn: the page's colors and defaults are written into it.
    Svg { text: String, sheet: Option<String> },
    /// A picture's file.
    File(Vec<u8>),
}

impl Figure {
    /// The SVG `source`, in `colors`, or why it is none.
    pub fn svg(source: &str, colors: &Colors) -> Result<Self, String> {
        if source.len() > MOST_SVG {
            return Err(format!("an SVG is no more than {} MiB", MOST_SVG >> 20));
        }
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
        let (size, wants_look, blanks, arrow) = {
            let document = parse(&text)?;
            let root = document.root_element();
            if root.tag_name().name() != "svg" {
                return Err(format!("it is <{}>, not <svg>", root.tag_name().name()));
            }
            if document
                .descendants()
                .any(|node| node.tag_name().name() == "image")
            {
                return Err("it has a picture in it, which only the page itself can have".into());
            }
            let has_arrow = document
                .descendants()
                .any(|node| node.attribute("id") == Some("arrow"));
            let arrow = text.contains("url(#arrow)") && !has_arrow;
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
            (size_of(&root)?, wants_look, blanks, arrow)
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
            size,
            drawn: Drawn::Svg { text, sheet },
        })
    }

    /// The picture `bytes`, of a file whose name ends with `name`.
    pub fn file(bytes: &[u8], name: &str, colors: &Colors) -> Result<Self, String> {
        if name.to_ascii_lowercase().ends_with(".svg") {
            let text = std::str::from_utf8(bytes).map_err(|_| "the SVG is not UTF-8")?;
            return Self::svg(text.trim_start_matches('\u{feff}'), colors);
        }
        if bytes.len() > MOST_BYTES {
            return Err(format!(
                "a picture is no more than {} MiB",
                MOST_BYTES >> 20
            ));
        }
        let (width, height) = reader(bytes)?
            .into_dimensions()
            .map_err(|error| error.to_string())?;
        if width == 0 || height == 0 {
            return Err("the picture is empty".into());
        }
        Ok(Self {
            size: [width as f32, height as f32],
            drawn: Drawn::File(bytes.to_vec()),
        })
    }

    /// One in the place of this, which cannot be drawn, that says why.
    pub fn refused(&self, why: &str) -> Self {
        let [width, height] = self.size;
        let why = why.replace('&', "&amp;").replace('<', "&lt;");
        let text = format!(
            "<svg xmlns=\"{SVG}\" viewBox=\"0 0 {width} {height}\"><text y=\"14\" font-size=\"13\" fill=\"#888\">not drawn: {why}</text></svg>"
        );
        Self {
            size: self.size,
            drawn: Drawn::Svg { text, sheet: None },
        }
    }

    /// How many bytes it is sent as.
    pub fn bytes(&self) -> usize {
        match &self.drawn {
            Drawn::Svg { text, sheet } => text.len() + sheet.as_ref().map_or(0, String::len),
            Drawn::File(bytes) => bytes.len(),
        }
    }

    /// Its pixels at this size, four bytes each. The colors are not multiplied by the
    /// alpha.
    pub fn draw(&self, [width, height]: [u32; 2]) -> Result<Vec<u8>, String> {
        let (text, sheet) = match &self.drawn {
            Drawn::Svg { text, sheet } => (text, sheet),
            Drawn::File(bytes) => {
                let picture = reader(bytes)?.decode().map_err(|error| error.to_string())?;
                let sized = (picture.width(), picture.height()) == (width, height);
                let picture = if sized {
                    picture
                } else {
                    picture.resize_exact(width, height, image::imageops::FilterType::Triangle)
                };
                return Ok(picture.into_rgba8().into_raw());
            }
        };
        let (fontdb, family) = fonts();
        let options = usvg::Options {
            fontdb: fontdb.clone(),
            font_family: family.clone(),
            style_sheet: Some(UNFILTERED.to_owned() + sheet.as_deref().unwrap_or_default()),
            default_size: usvg::Size::from_wh(self.size[0], self.size[1])
                .ok_or("it has no size")?,
            image_href_resolver: usvg::ImageHrefResolver {
                // A picture can say that it is of any size.
                resolve_data: Box::new(|_, _, _| None),
                // A file, which is the machine's it is drawn on, or an address.
                resolve_string: Box::new(|_, _| None),
            },
            ..Default::default()
        };
        let tree =
            usvg::Tree::from_xmltree(&parse(text)?, &options).map_err(|error| error.to_string())?;
        let mut pixels = tiny_skia::Pixmap::new(width, height).ok_or("it is too large to draw")?;
        let size = tree.size();
        let scale = tiny_skia::Transform::from_scale(
            width as f32 / size.width(),
            height as f32 / size.height(),
        );
        resvg::render(&tree, scale, &mut pixels.as_mut());
        let straight = |pixel: &tiny_skia::PremultipliedColorU8| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        };
        Ok(pixels.pixels().iter().flat_map(straight).collect())
    }
}

/// Reads a picture's file.
fn reader(bytes: &[u8]) -> Result<image::ImageReader<std::io::Cursor<&[u8]>>, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    reader.limits(limits);
    Ok(reader)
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

/// No DTD: an entity can stand for far more than was sent. Nor one so deep that drawing it
/// has no stack for that.
fn parse(text: &str) -> Result<roxmltree::Document<'_>, String> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        ..Default::default()
    };
    let document = roxmltree::Document::parse_with_options(text, options)
        .map_err(|error| error.to_string())?;
    let (mut node, mut deep) = (document.root(), 0);
    loop {
        if let Some(child) = node.first_child() {
            (node, deep) = (child, deep + 1);
            if deep > DEEPEST {
                return Err("its elements are too deep in each other".into());
            }
            continue;
        }
        while node.next_sibling().is_none() {
            let Some(parent) = node.parent() else {
                return Ok(document);
            };
            (node, deep) = (parent, deep - 1);
        }
        node = node.next_sibling().expect("the one just found");
    }
}

/// How large the SVG says it is, in points: its width and height, or for
/// what it does not say, or says as a part of what it is in, its view box.
fn size_of(root: &roxmltree::Node) -> Result<[f32; 2], String> {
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
        [_, _, width, height] if width > 0.0 && height > 0.0 => Some([width, height]),
        _ => None,
    };
    let size = match (length("width"), length("height"), view) {
        (Some(width), Some(height), _) => [width, height],
        (Some(width), None, Some(view)) => view.map(|side| side * width / view[0]),
        (None, Some(height), Some(view)) => view.map(|side| side * height / view[1]),
        (None, None, Some(view)) => view,
        _ => return Err("the SVG says no size: give it a viewBox".into()),
    };
    if size.iter().all(|side| (0.01..=100_000.0).contains(side)) {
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
            let ends = |c| matches!(c, ';' | '}' | '"' | '\'' | '<');
            // One that is longer is no color, and is as if it was not there.
            let mut near = value
                .char_indices()
                .take_while(|(at, _)| *at <= LONGEST_VALUE);
            if let Some((to, _)) = near.find(|(_, c)| ends(*c)) {
                found.insert(name.to_owned(), value[..to].trim().to_owned());
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> Colors {
        Colors {
            text: [1, 2, 3],
            a: [10, 20, 30],
            panel: [200, 0, 0],
            ..Colors::default()
        }
    }
    fn svg(source: &str) -> Result<Figure, String> {
        Figure::svg(source, &colors())
    }
    fn text(figure: &Figure) -> &str {
        let Drawn::Svg { text, .. } = &figure.drawn else {
            panic!("no SVG")
        };
        text
    }
    /// The pixel in the middle of `source`.
    fn middle(source: &str) -> [u8; 4] {
        let pixels = svg(source).unwrap().draw([20, 20]).unwrap();
        pixels.as_chunks().0[10 * 20 + 10]
    }

    #[test]
    fn a_diagram_has_the_pages_colors_by_variable_and_by_class() {
        let one =
            r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="var(--a)"/></svg>"#;
        assert_eq!(middle(one), [10, 20, 30, 255]);
        // The page's look, for a part that names only what it is.
        let two = r#"<svg viewBox="0 0 10 10"><rect class="box" width="10" height="10"/></svg>"#;
        assert_eq!(middle(two), [200, 0, 0, 255]);
        // What it says itself stands, and a fallback is for a name no one has.
        let own = r#"<svg viewBox="0 0 10 10"><style>svg { --a: #00ff00 }</style><rect width="10" height="10" fill="var(--a)"/></svg>"#;
        assert_eq!(middle(own), [0, 255, 0, 255]);
        let other = r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="var(--x, rgb(0, 0, 255))"/></svg>"#;
        assert_eq!(middle(other), [0, 0, 255, 255]);
        // What is seen through has its own color.
        let thin = r##"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="#fff" opacity="0.5"/></svg>"##;
        assert_eq!(middle(thin), [255, 255, 255, 128]);
    }

    #[test]
    fn text_with_no_color_has_the_pages_only_in_a_diagram_drawn_for_one() {
        let ours = svg(r#"<svg viewBox="0 0 9 9"><text class="name" x="1">a</text><g fill="red"><text>b</text></g></svg>"#).unwrap();
        assert_eq!(text(&ours).matches("fill=\"#010203\"").count(), 1);
        let theirs =
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><text>a</text></svg>"#;
        assert_eq!(
            svg(theirs).unwrap().drawn,
            Drawn::Svg {
                text: theirs.into(),
                sheet: None
            }
        );
    }

    #[test]
    fn an_arrowhead_is_there_to_be_named_unless_there_is_one() {
        let named =
            r##"<svg viewBox="0 0 9 9"><path d="M0 0L9 9" marker-end="url(#arrow)"/></svg>"##;
        assert!(text(&svg(named).unwrap()).contains("<marker id=\"arrow\""));
        let own = r##"<svg viewBox="0 0 9 9"><marker id="arrow"/><path marker-end="url(#arrow)"/></svg>"##;
        assert_eq!(text(&svg(own).unwrap()).matches("<marker").count(), 1);
    }

    #[test]
    fn a_size_is_the_width_and_height_or_the_view_box() {
        let size = |attributes: &str| svg(&format!("<svg {attributes}/>")).map(|svg| svg.size);
        assert_eq!(size(r#"width="30px" height="20""#), Ok([30.0, 20.0]));
        assert_eq!(
            size(r#"viewBox="0,0 720 160" width="100%""#),
            Ok([720.0, 160.0])
        );
        assert_eq!(
            size(r#"viewBox="0 0 720 160" width="360""#),
            Ok([360.0, 80.0])
        );
        assert!(size("").unwrap_err().contains("viewBox"));
        assert!(size(r#"width="1e9" height="1""#).is_err());
    }

    #[test]
    fn what_is_no_svg_or_would_load_or_grow_is_refused() {
        let error = |source: &str| svg(source).err();
        assert!(error("<p>hello</p>").unwrap().contains("not <svg>"));
        assert!(error("<svg viewBox='0 0 1 1'>").is_some());
        assert!(
            error("<!DOCTYPE svg [<!ENTITY a \"b\">]><svg viewBox='0 0 1 1'>&a;</svg>").is_some()
        );
        // One that declares nothing is only a line more.
        let plain = "<?xml version=\"1.0\"?>\n<!DOCTYPE svg PUBLIC \"a\"\n \"b.dtd\">\n<!-- x --><svg viewBox='0 0 1 1'/>";
        assert_eq!(error(plain), None);
        // Nor a picture, wherever it is: one can say that it is of any size.
        for picture in ["C:/a.png", "data:image/png;base64,iVBORw0KGgo="] {
            let picture = format!("<svg viewBox='0 0 1 1'><image href='{picture}'/></svg>");
            assert!(error(&picture).unwrap().contains("a picture in it"));
        }
    }

    #[test]
    fn a_picture_of_pixels_is_drawn_at_the_size_asked_for() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 2, image::Rgba([9, 8, 7, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let figure = Figure::file(&png, "a.png", &colors()).unwrap();
        assert_eq!(figure.size, [4.0, 2.0]);
        let drawn = figure.draw([8, 4]).unwrap();
        assert_eq!(
            (drawn.len(), &drawn[36..40]),
            (8 * 4 * 4, &[9, 8, 7, 255][..])
        );
        assert!(Figure::file(b"no picture", "a.png", &colors()).is_err());
    }

    #[test]
    fn one_that_is_too_deep_is_refused() {
        let nested = |deep| {
            svg(&format!(
                "<svg viewBox='0 0 9 9'>{}{}</svg>",
                "<g>".repeat(deep),
                "</g>".repeat(deep)
            ))
        };
        assert!(nested(DEEPEST - 2).unwrap().draw([9, 9]).is_ok());
        assert!(nested(DEEPEST).is_err() && nested(100_000).is_err());
    }

    #[test]
    fn an_ordinary_diagram_is_drawn() {
        // Arrows at both ends and a style sheet, as Mermaid writes them.
        let marker =
            "<marker id='m' markerWidth='9' markerHeight='9'><path d='M0 0L9 5L0 9z'/></marker>";
        let edge = "<path class='line' d='M5 5L20 9L40 40L90 90' marker-start='url(#m)' marker-end='url(#m)'/>";
        let rules = ".line { stroke: #333; fill: none }".repeat(200);
        let sheet = format!(
            "<style>{rules}@font-face {{ src: url(data:font/woff2;base64,{}) }}</style>",
            "A".repeat(200_000)
        );
        let text = "<g>\n    <title>a frame</title>\n    <text>a frame</text>\n</g>".repeat(1000);
        let diagram = format!(
            "<svg viewBox='0 0 100 100'>{sheet}{marker}{}{text}</svg>",
            edge.repeat(100)
        );
        let drawn = svg(&diagram).unwrap().draw([100, 100]).unwrap();
        assert!(drawn.iter().any(|part| *part != 0));
        let pattern = "<pattern id='p' width='40' height='40' patternUnits='userSpaceOnUse'><rect width='40' height='40' fill='red'/></pattern>";
        let filled = "<rect width='100' height='100' fill='url(#p)'/>";
        let source = format!("<svg viewBox='0 0 100 100'>{pattern}{filled}</svg>");
        assert_eq!(middle(&source), [255, 0, 0, 255]);
    }

    #[test]
    fn what_has_a_filter_is_drawn_without_it() {
        let filter = "<filter id='f'><feTurbulence numOctaves='4000000000'/></filter>";
        let red = "width='100' height='100' fill='red'";
        for filtered in [
            format!("<rect filter='url(#f)' {red}/>"),
            format!("<g style='filter: url(#f) !important'><rect {red}/></g>"),
            format!("<style>#r {{ filter: blur(9px) !important }}</style><rect id='r' {red}/>"),
            format!(
                "<rect class='box' style='fill: red; stroke: none; filter: url(#gone)' {red}/>"
            ),
        ] {
            let source = format!("<svg viewBox='0 0 100 100'>{filter}{filtered}</svg>");
            assert_eq!(middle(&source), [255, 0, 0, 255], "{filtered}");
        }
    }

    #[test]
    fn why_one_is_not_drawn_is_said_in_its_place() {
        let refused = svg("<svg viewBox='0 0 300 20'/>").unwrap();
        let pixels = refused.refused("a < b & c").draw([300, 20]).unwrap();
        assert!(pixels.iter().any(|part| *part != 0));
    }

    #[test]
    fn a_variable_has_a_short_value() {
        assert_eq!(declared("--a: red; --b: blue }")["a"], "red");
        assert!(declared(&"--a: ".repeat(100_000)).is_empty());
    }
}
