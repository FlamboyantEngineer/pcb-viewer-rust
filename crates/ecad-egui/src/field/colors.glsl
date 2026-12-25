// The colours of a ColorScale, for every shader that shows values.
uniform sampler2D u_palette;
// ecad_field::Coefficients.
uniform int u_log;
uniform int u_wrap;
uniform float u_offset;
uniform float u_gain;
uniform float u_low;
uniform float u_high;
// Physical pixels for each point, for the size of the patterns.
uniform float u_density;

const int VALID = 0;
const int MASKED = 1;
const int MISSING = 2;
const int NOT_FINITE = 3;
// MISSING where the places without a value are what is looked at.
const int NO_DATA = 4;

// Stripes in screen space tell what no colour of the scale can.
float stripe(vec2 across, float period) {
    float x = dot(gl_FragCoord.xy / u_density, across) / period;
    return step(0.5, fract(x));
}

// A value that is past a bound by no more than interpolation and arithmetic leave is at the bound.
// ecad_field::ColorScale::position does the same.
float settled(float value) {
    float widest = max(abs(u_low), abs(u_high));
    vec2 slack = 1e-6 * (u_log == 1 ? vec2(abs(u_low), abs(u_high)) : vec2(widest));
    if (value < u_low && value >= u_low - slack.x) return u_low;
    if (value > u_high && value <= u_high + slack.y) return u_high;
    return value;
}

bool inScale(float value) {
    return !(u_log == 1 && value <= 0.0) && value >= u_low && value <= u_high;
}

vec3 scaleColor(float value) {
    if (u_log == 1 && value <= 0.0) {
        return mix(vec3(0.62), vec3(0.45), stripe(vec2(0.0, 1.0), 5.0));
    }
    if (value < u_low || value > u_high) {
        bool below = value < u_low;
        vec3 end = texelFetch(u_palette, ivec2(below ? 0 : 255, 0), 0).rgb;
        float light = dot(end, vec3(0.2126, 0.7152, 0.0722));
        vec3 other = light > 0.5 ? vec3(0.0) : vec3(1.0);
        vec2 across = below ? vec2(0.7071, 0.7071) : vec2(0.7071, -0.7071);
        return mix(end, other, 0.7 * step(0.7, fract(dot(gl_FragCoord.xy / u_density, across) / 7.0)));
    }
    float x = ((u_log == 1 ? log(value) : value) - u_offset) * u_gain;
    float t = u_wrap == 1 ? x - floor(x) : clamp(x, 0.0, 1.0);
    return texture(u_palette, vec2((t * 255.0 + 0.5) / 256.0, 0.5)).rgb;
}

vec3 noValueColor(int why) {
    if (why == NO_DATA) {
        return mix(vec3(0.15, 0.38, 0.78), vec3(0.56, 0.72, 1.0), stripe(vec2(0.7071, -0.7071), 5.0));
    }
    if (why == MASKED) {
        return mix(vec3(0.30), vec3(0.42), stripe(vec2(0.7071, 0.7071), 6.0) * stripe(vec2(0.7071, -0.7071), 6.0));
    }
    return why == NOT_FINITE ? vec3(1.0, 0.0, 0.75) : vec3(0.55);
}
