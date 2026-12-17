#include <metal_stdlib>
using namespace metal;

// Match AnyoneRenderCell (anyone_core.h) and FrameUniforms (Swift).
struct Cell {
    uint slot, foreground, background;
    ushort flags, reserved;
};
static_assert(sizeof(Cell) == 16, "Rust/Metal frame cell ABI");
struct Uniforms {
    uint2 cellSize, targetSize, origin;
    uint cols, slotsPerRow;
    uint2 cursor;
    uint cursorStyle, cursorVisible, cursorColor, selectionBackground, background;
    uint stroke, underlineY, strikeY, baselineY;
};
static_assert(sizeof(Uniforms) == 80, "Swift/Metal frame uniforms");
constant ushort hidden = 1 << 5, faint = 1 << 2, strike = 1 << 6, overline = 1 << 7;
constant ushort underlineMask = 7 << 8, wide = 1 << 11, spacer = 1 << 12, selected = 1 << 13;
constant ushort decorations = strike | overline | underlineMask;
constant uint2 corners[6] = {{0,0}, {1,0}, {0,1}, {1,0}, {1,1}, {0,1}};

struct Vertex {
    float4 position [[position]];
    uint color [[flat]];
    uint glyph [[flat]];
    uint glyphOffset [[flat]];
    uint flags [[flat]];
    uint cursorMode [[flat]];
    uint cursorOffset [[flat]];
    uint cursorWidth [[flat]];
    uint cursorColor [[flat]];
};

float4 rgba(uint c) {
    return float4(c & 255u, (c >> 8) & 255u, (c >> 16) & 255u, c >> 24) / 255.0;
}

float luminance(uint color) {
    float3 rgb = rgba(color).rgb;
    float3 linear = select(rgb / 12.92, pow((rgb + 0.055) / 1.055, float3(2.4)), rgb > 0.04045);
    return dot(linear, float3(0.2126, 0.7152, 0.0722));
}

uint contrastingColor(uint preferred, uint background, float minimum) {
    float fg = luminance(preferred), bg = luminance(background);
    if (max(fg, bg) + 0.05 >= minimum * (min(fg, bg) + 0.05)) return preferred;
    return bg > 0.179 ? 0xff000000u : 0xffffffffu; // Whichever of black/white contrasts more.
}

uint cursorColor(bool isSelected, constant Uniforms &u) {
    return isSelected ? contrastingColor(u.cursorColor, u.selectionBackground, 3.0) : u.cursorColor;
}

float4 position(uint2 xy, uint index, constant Uniforms &u) {
    float2 p = float2(u.origin + (xy + corners[index]) * u.cellSize) / float2(u.targetSize);
    return float4(p.x * 2 - 1, 1 - p.y * 2, 0, 1);
}

uint cursorWidth(uint2 xy, constant Uniforms &u, const device Cell *cells) {
    if (!u.cursorVisible || xy.y != u.cursor.y || xy.x < u.cursor.x || xy.x > u.cursor.x + 1)
        return 0;
    uint span = u.cursorStyle != 0 && (cells[u.cursor.y * u.cols + u.cursor.x].flags & wide) ? 2 : 1;
    return xy.x < u.cursor.x + span ? span : 0;
}

vertex Vertex terminalBackground(uint v [[vertex_id]], uint i [[instance_id]],
                                 const device Cell *cells [[buffer(0)]],
                                 constant Uniforms &u [[buffer(1)]]) {
    uint2 xy = uint2(i % u.cols, i / u.cols);
    Vertex out = {};
    Cell c = cells[i];
    bool isSelected = c.flags & selected;
    uint bg = isSelected ? u.selectionBackground : c.background;
    out.color = u.cursorStyle == 1 && cursorWidth(xy, u, cells) ? cursorColor(isSelected, u) : bg;
    // A degenerate quad incurs no fragment work for default backgrounds.
    out.position = (out.color >> 24) ? position(xy, v, u) : float4(2, 2, 0, 1);
    return out;
}

fragment float4 terminalSolid(Vertex in [[stage_in]]) { return rgba(in.color); }

vertex Vertex terminalGlyph(uint v [[vertex_id]], uint i [[instance_id]],
                            const device Cell *cells [[buffer(0)]],
                            constant Uniforms &u [[buffer(1)]]) {
    uint2 xy = uint2(i % u.cols, i / u.cols);
    Cell c = cells[i];
    Vertex out = {};
    out.color = c.foreground;
    out.flags = c.flags;
    out.glyph = c.slot;
    if ((c.flags & spacer) && xy.x && (cells[i - 1].flags & wide)) {
        Cell head = cells[i - 1];
        out.glyph = head.slot;
        out.glyphOffset = u.cellSize.x;
        out.color = head.foreground;
        out.flags = head.flags;
    }
    bool isSelected = c.flags & selected;
    uint span = cursorWidth(xy, u, cells);
    if (span) {
        out.cursorMode = u.cursorStyle + 1; // zero means no cursor
        out.cursorOffset = (xy.x - u.cursor.x) * u.cellSize.x;
        out.cursorWidth = span * u.cellSize.x;
        out.cursorColor = cursorColor(isSelected, u);
        if (u.cursorStyle == 1) {
            if (isSelected) {
                out.color = contrastingColor(u.background, out.cursorColor, 4.5);
                out.flags &= ~faint;
            } else {
                out.color = c.background >> 24 ? c.background : u.background;
            }
        }
    }
    if (out.flags & hidden) {
        out.glyph = 0;
        out.flags &= ~decorations;
    }
    out.position = out.glyph || (out.flags & decorations) || (span && u.cursorStyle != 1)
        ? position(xy, v, u) : float4(2, 2, 0, 1);
    return out;
}

fragment float4 terminalInk(Vertex in [[stage_in]], constant Uniforms &u [[buffer(1)]],
                            texture2d<float, access::read> atlas [[texture(0)]],
                            const device uchar *colorFlags [[buffer(2)]]) {
    uint2 absolute = uint2(in.position.xy) - u.origin;
    uint2 p = absolute % u.cellSize;
    uint h = u.cellSize.y, t = u.stroke;
    uint cx = p.x + in.cursorOffset;
    if ((in.cursorMode == 1 && cx < t) ||
        (in.cursorMode == 3 && p.y >= h - t) ||
        (in.cursorMode == 4 && (cx < t || cx + t >= in.cursorWidth || p.y < t || p.y >= h - t)))
        return rgba(in.cursorColor);

    float4 fg = rgba(in.color);
    float opacity = (in.flags & faint) ? 0.55 : 1.0;
    uint kind = (in.flags & underlineMask) >> 8;
    bool decorated = ((in.flags & overline) && p.y < t) ||
                     ((in.flags & strike) && p.y >= u.strikeY && p.y < u.strikeY + t);
    bool underlined = false;
    uint compactBase = max(u.baselineY, min(u.underlineY, h - min(h, 3 * t)));
    if (kind == 1 || kind == 2 || kind == 4 || kind == 5) {
        uint base = kind == 2 ? compactBase : u.underlineY;
        uint period = (kind == 4 ? 3 : 6) * t;
        bool pattern = kind <= 2 || absolute.x % period < (kind == 4 ? t : 4 * t);
        underlined = pattern && p.y >= base && p.y < base + t;
        underlined |= kind == 2 && p.y >= base + 2 * t && p.y < base + 3 * t;
    } else if (kind == 3) {
        float phase = float(absolute.x % (8 * t)) * (6.2831853 / float(8 * t));
        float wave = float(compactBase) + 1.5 * float(t) + sin(phase) * float(t);
        underlined = abs(float(p.y) + 0.5 - wave) <= float(t) / 2;
    }
    if (decorated) return float4(fg.rgb * opacity, opacity);
    if (!in.glyph) {
        if (underlined) return float4(fg.rgb * opacity, opacity);
        discard_fragment();
    }
    uint index = in.glyph - 1;
    uint2 origin = uint2(index % u.slotsPerRow, index / u.slotsPerRow) * u.cellSize;
    uint2 sampleAt = origin + p + uint2(in.glyphOffset, 0);
    float4 ink = atlas.read(sampleAt);
    // The fixed row height may not fit two strokes and a deep descender.
    // Skip ink (and the pixel immediately below it) rather than crossing it.
    if (underlined && ink.a == 0 && (!p.y || atlas.read(sampleAt - uint2(0, 1)).a == 0))
        return float4(fg.rgb * opacity, opacity);
    if (!colorFlags[in.glyph] || in.cursorMode == 2) ink.rgb = fg.rgb * ink.a;
    return ink * opacity;
}
