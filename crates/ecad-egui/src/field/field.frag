in vec3 v_position;
centroid in float v_value;
in vec3 v_none;
// Values from the vertices, or from a grid: its rows turn a scene point into grid coordinates and
// a height above it.
uniform int u_grid;
uniform vec4 u_row[3];
uniform ivec2 u_size;
uniform float u_reach;
uniform highp sampler2D u_values;
// Whether a sample is the value, or the two parts of a number or of a vector that swings, and how
// much of each part counts now.
uniform highp int u_form;
uniform highp vec2 u_turn;
uniform float u_isoline_gain;
uniform float u_opacity;
// Whether values are left out, to see only the places without one.
uniform int u_only_gaps;
out vec4 out_color;

const int LINEAR = 2;

// The value of a sample and why there is none.
vec2 sampleAt(ivec2 at) {
    vec4 first = texelFetch(u_values, at, 0);
    if (u_form == 0) return first.rg;
    // Cycle::at. Of vectors the second parts lie after all rows of the first ones.
    if (u_form == 1) return vec2(first.r * u_turn.x + first.b * u_turn.y, first.g);
    vec4 second = texelFetch(u_values, at + ivec2(0, u_size.y), 0);
    return vec2(length(first.rba * u_turn.x + second.rba * u_turn.y), first.g);
}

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
        vec2 texel = sampleAt(ivec2(floor(at + 0.5)));
        value = texel.r;
        why = int(texel.g + 0.5);
        return;
    }
    ivec2 low = ivec2(floor(at));
    ivec2 high = min(low + 1, u_size - 1);
    vec2 f = at - vec2(low);
    // On a sample, to within rounding, that sample alone counts.
    f = mix(mix(f, vec2(0.0), lessThan(f, vec2(1e-4))), vec2(1.0), greaterThan(f, vec2(1.0 - 1e-4)));
    vec2 a = sampleAt(low);
    vec2 b = sampleAt(ivec2(high.x, low.y));
    vec2 c = sampleAt(ivec2(low.x, high.y));
    vec2 d = sampleAt(high);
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
    value = settled(value);
    // Neighbouring pixels are asked before any of them leaves.
    float level = (u_log == 1 ? log(max(value, 1e-38)) : value) * u_isoline_gain;
    float width = fwidth(level);
    // A phase jumps where a turn ends, half a turn from where this one does.
    float turned = fract((value - u_offset) * u_gain + 0.5) / u_gain * u_isoline_gain;
    if (u_wrap == 1) width = min(width, fwidth(turned));
    if (why == (u_only_gaps == 1 ? VALID : MISSING) || clipped(v_position)) discard;

    vec3 color;
    if (why != VALID) {
        color = noValueColor(why == MISSING ? NO_DATA : why);
    } else {
        color = scaleColor(value);
        // Where the value hardly changes it has no line, also when it is at a level.
        if (inScale(value) && u_isoline_gain > 0.0 && width > 1e-4 && width < 0.5) {
            float off = abs(fract(level - 0.5) - 0.5) / (width * u_density);
            float light = dot(color, vec3(0.2126, 0.7152, 0.0722));
            vec3 ink = light > 0.45 ? vec3(0.0) : vec3(1.0);
            color = mix(ink, color, 0.35 + 0.65 * smoothstep(0.4, 1.0, off));
        }
    }
    out_color = vec4(color * u_opacity, u_opacity);
}
