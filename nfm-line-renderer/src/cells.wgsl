// Cells of one size: what is behind them, and glyphs over that. Colors are
// sRGB, and blended in linear light. That makes text thinner or bolder than it
// was drawn to be, by how light it is and what it is on: `text_fragment` undoes
// that, as Ghostty does.
struct Globals {
    // From pixels after the first cell's corner to the picture's place: multiplied,
    // and then added.
    scale: vec2<f32>,
    shift: vec2<f32>,
    // In pixels.
    cell: vec2<f32>,
    // The cell that a block cursor is on, how many it takes, and the color of
    // the text in them.
    cursor: vec2<u32>,
    cursor_cells: u32,
    cursor_text: u32,
}
var<immediate> globals: Globals;
@group(0) @binding(0) var letters: texture_2d<f32>;
@group(0) @binding(1) var colored: texture_2d<f32>;

fn linear(v: vec3<f32>) -> vec3<f32> {
    return select(v / 12.92, pow((v + 0.055) / 1.055, vec3(2.4)), v > vec3(0.04045));
}
fn gamma(v: vec3<f32>) -> vec3<f32> {
    return select(v * 12.92, 1.055 * pow(max(v, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055, v > vec3(0.0031308));
}
fn color(v: vec4<u32>) -> vec4<f32> {
    let c = vec4<f32>(v) / 255.0;
    return vec4(linear(c.rgb) * c.a, c.a);
}
fn luminance(v: vec3<f32>) -> f32 { return dot(v, vec3(0.2126, 0.7152, 0.0722)); }
fn corner(vertex: u32) -> vec2<f32> { return vec2(f32(vertex & 1u), f32(vertex >> 1u)); }
// Where a place is that is so far from the first cell, in pixels.
fn place(at: vec2<f32>) -> vec4<f32> {
    return vec4(at * globals.scale + globals.shift, 0.0, 1.0);
}

struct Fill {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}
@vertex fn fill_vertex(
    @builtin(vertex_index) vertex: u32,
    @location(0) cell: vec2<u32>,
    @location(1) cells: u32,
    @location(2) rgba: vec4<u32>,
) -> Fill {
    let size = vec2(f32(cells), 1.0);
    return Fill(place(globals.cell * (vec2<f32>(cell) + size * corner(vertex))), color(rgba));
}
@fragment fn fill_fragment(in: Fill) -> @location(0) vec4<f32> { return in.color; }

struct Text {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) behind: vec3<f32>,
    @location(3) @interpolate(flat) colored: u32,
}
@vertex fn text_vertex(
    @builtin(vertex_index) vertex: u32,
    @location(0) at: vec2<u32>,
    @location(1) size: vec2<u32>,
    // Of the glyph's top left: from the left of its cell, and up from the bottom.
    @location(2) offset: vec2<i32>,
    @location(3) cell: vec2<u32>,
    @location(4) rgba: vec4<u32>,
    // The last is 1 for a glyph with colors of its own, and 2 for the cursor.
    @location(5) behind: vec4<u32>,
) -> Text {
    let inside = vec2<f32>(size) * corner(vertex);
    // A cell of a line whose text has another size can have a part of a pixel.
    let foot = floor(globals.cell * vec2(f32(cell.x), f32(cell.y) + 1.0) + 0.5);
    let top_left = foot + vec2(f32(offset.x), -f32(offset.y));
    var out: Text;
    out.position = place(top_left + inside);
    out.at = vec2<f32>(at) + inside;
    out.color = color(rgba);
    let after = cell - globals.cursor;
    if (behind.a != 2u && cell.y == globals.cursor.y && after.x < globals.cursor_cells) {
        out.color = color(unpack4xU8(globals.cursor_text));
    }
    out.behind = color(vec4(behind.rgb, 255u)).rgb;
    out.colored = behind.a & 1u;
    return out;
}
@fragment fn text_fragment(in: Text) -> @location(0) vec4<f32> {
    let at = vec2<i32>(in.at);
    if (in.colored == 1u) { return textureLoad(colored, at, 0); }
    var part = textureLoad(letters, at, 0).r;
    let text = luminance(in.color.rgb);
    let behind = luminance(in.behind);
    if (abs(text - behind) > 0.001) {
        let blended = gamma(vec3(text)).x * part + gamma(vec3(behind)).x * (1.0 - part);
        part = clamp((linear(vec3(blended)).x - behind) / (text - behind), 0.0, 1.0);
    }
    return in.color * part;
}

@group(0) @binding(0) var pixels: texture_2d<f32>;
@group(0) @binding(1) var smooth_pixels: sampler;

struct Picture {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
}
@vertex fn picture_vertex(
    @builtin(vertex_index) vertex: u32,
    @location(0) cell: vec2<f32>,
    @location(1) offset: vec2<f32>,
    @location(2) size: vec2<f32>,
    // The part of the picture that is drawn: its place and its size.
    @location(3) source: vec4<f32>,
) -> Picture {
    let at = corner(vertex);
    return Picture(
        place(globals.cell * cell + offset + size * at),
        (source.xy + source.zw * at) / vec2<f32>(textureDimensions(pixels)),
    );
}
@fragment fn picture_fragment(in: Picture) -> @location(0) vec4<f32> {
    let c = textureSample(pixels, smooth_pixels, in.at);
    return vec4(c.rgb * c.a, c.a);
}
