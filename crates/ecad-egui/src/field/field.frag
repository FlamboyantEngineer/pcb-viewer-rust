in vec3 v_position;
in float v_value;
in vec3 v_none;
// Values from the vertices, or from a grid: its rows turn a scene point into grid coordinates and
// a height above it.
uniform int u_grid;
uniform vec4 u_row[3];
uniform ivec2 u_size;
uniform float u_reach;
uniform highp sampler2D u_values;
uniform sampler2D u_palette;
// ecad_field::Coefficients.
uniform int u_log;
uniform int u_wrap;
uniform float u_offset;
uniform float u_gain;
uniform float u_low;
uniform float u_high;
uniform float u_isoline_gain;
uniform float u_opacity;
// Physical pixels for each point, for the size of the patterns.
uniform float u_density;
out vec4 out_color;

const int VALID = 0;
const int MASKED = 1;
const int MISSING = 2;
const int NOT_FINITE = 3;

const int LINEAR = 2;

// Grid2::read: the value and why there is none.
void readGrid(out float value, out int why) {
    vec4 p = vec4(v_position, 1.0);
    vec2 at = vec2(dot(u_row[0], p), dot(u_row[1], p));
    vec2 far = vec2(u_size - 1);
    float reach = u_grid == LINEAR ? 1e-4 : 0.5;
    value = 0.0;
    why = MISSING;
    if (abs(dot(u_row[2], p)) > u_reach) return;
    if (any(lessThan(at, vec2(-reach))) || any(greaterThan(at, far + reach))) return;
    at = clamp(at, vec2(0.0), far);
    if (u_grid != LINEAR) {
        vec2 texel = texelFetch(u_values, ivec2(floor(at + 0.5)), 0).rg;
        value = texel.r;
        why = int(texel.g + 0.5);
        return;
    }
    ivec2 low = ivec2(floor(at));
    ivec2 high = min(low + 1, u_size - 1);
    vec2 f = at - vec2(low);
    // On a sample, to within rounding, that sample alone counts.
    f = mix(mix(f, vec2(0.0), lessThan(f, vec2(1e-4))), vec2(1.0), greaterThan(f, vec2(1.0 - 1e-4)));
    vec2 a = texelFetch(u_values, low, 0).rg;
    vec2 b = texelFetch(u_values, ivec2(high.x, low.y), 0).rg;
    vec2 c = texelFetch(u_values, ivec2(low.x, high.y), 0).rg;
    vec2 d = texelFetch(u_values, high, 0).rg;
    vec4 w = vec4((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y);
    vec4 values = vec4(a.r, b.r, c.r, d.r);
    // Grid2::sample_cyclic: a phase goes the short way round.
    if (u_wrap == 1) values -= floor((values - a.r) * u_gain + 0.5) / u_gain;
    // Rounding must not take it past the samples, and with them past the end of the scale.
    vec2 least = min(values.xy, values.zw);
    vec2 most = max(values.xy, values.zw);
    value = clamp(dot(w, values), min(least.x, least.y), max(most.x, most.y));
    // A corner with no weight has no say.
    vec4 none = vec4(a.g, b.g, c.g, d.g) * vec4(greaterThan(w, vec4(0.0)));
    why = VALID;
    for (int k = NOT_FINITE; k >= MASKED; k--) {
        if (any(lessThan(abs(none - float(k)), vec4(0.5)))) why = k;
    }
}

// Stripes in screen space tell what no colour of the scale can.
float stripe(vec2 across, float period) {
    float x = dot(gl_FragCoord.xy / u_density, across) / period;
    return step(0.5, fract(x));
}

void main() {
    float value = v_value;
    int why = VALID;
    // Up to what interpolation leaves at the edge of a triangle, a corner without a value takes
    // the whole triangle.
    const float edge = 1e-5;
    if (u_grid != 0) {
        readGrid(value, why);
    } else if (v_none.x > edge) {
        why = MASKED;
    } else if (v_none.y > edge) {
        why = MISSING;
    } else if (v_none.z > edge) {
        why = NOT_FINITE;
    }
    // Neighbouring pixels are asked before any of them leaves.
    float level = (u_log == 1 ? log(max(value, 1e-38)) : value) * u_isoline_gain;
    float width = fwidth(level);
    // A phase jumps where a turn ends, half a turn from where this one does.
    float turned = fract((value - u_offset) * u_gain + 0.5) / u_gain * u_isoline_gain;
    if (u_wrap == 1) width = min(width, fwidth(turned));
    if (why == MISSING || clipped(v_position)) discard;

    vec3 color;
    if (why == MASKED) {
        color = mix(vec3(0.30), vec3(0.42), stripe(vec2(0.7071, 0.7071), 6.0) * stripe(vec2(0.7071, -0.7071), 6.0));
    } else if (why == NOT_FINITE) {
        color = vec3(1.0, 0.0, 0.75);
    } else if (u_log == 1 && value <= 0.0) {
        color = mix(vec3(0.62), vec3(0.45), stripe(vec2(0.0, 1.0), 5.0));
    } else if (value < u_low || value > u_high) {
        bool below = value < u_low;
        vec3 end = texelFetch(u_palette, ivec2(below ? 0 : 255, 0), 0).rgb;
        float light = dot(end, vec3(0.2126, 0.7152, 0.0722));
        vec3 other = light > 0.5 ? vec3(0.0) : vec3(1.0);
        vec2 across = below ? vec2(0.7071, 0.7071) : vec2(0.7071, -0.7071);
        color = mix(end, other, 0.7 * step(0.7, fract(dot(gl_FragCoord.xy / u_density, across) / 7.0)));
    } else {
        float x = ((u_log == 1 ? log(value) : value) - u_offset) * u_gain;
        float t = u_wrap == 1 ? x - floor(x) : clamp(x, 0.0, 1.0);
        color = texture(u_palette, vec2((t * 255.0 + 0.5) / 256.0, 0.5)).rgb;
        // Where the value hardly changes it has no line, also when it is at a level.
        if (u_isoline_gain > 0.0 && width > 1e-4 && width < 0.5) {
            float off = abs(fract(level - 0.5) - 0.5) / (width * u_density);
            float light = dot(color, vec3(0.2126, 0.7152, 0.0722));
            vec3 ink = light > 0.45 ? vec3(0.0) : vec3(1.0);
            color = mix(ink, color, 0.35 + 0.65 * smoothstep(0.4, 1.0, off));
        }
    }
    out_color = vec4(color * u_opacity, u_opacity);
}
