// A piece of a line as a strip of the same width everywhere on the screen.
// Which end, and which side of the line.
in vec2 a_corner;
// The place, the magnitude and why it has none, at both ends.
in vec3 a_start;
in vec2 a_start_value;
in vec3 a_end;
in vec2 a_end_value;
uniform mat4 u_vp;
uniform vec4 u_eye;
uniform float u_lift;
uniform vec2 u_viewport;
// Half the width in pixels.
uniform float u_radius;
flat out vec4 v_ends;
flat out vec2 v_depths;
flat out vec3 v_start;
flat out vec3 v_end;
flat out vec4 v_values;
// The place on the screen times w, and w: their quotient runs evenly over the screen.
out vec3 v_at;

void main() {
    vec4 a = placed(a_start);
    vec4 b = placed(a_end);
    v_start = a_start;
    v_end = a_end;
    v_values = vec4(a_start_value, a_end_value);
    // What lies behind the eye has no place on the screen.
    float near_a = a.z + a.w;
    float near_b = b.z + b.w;
    if (near_a <= 0.0 && near_b <= 0.0) {
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        v_ends = vec4(0.0);
        v_depths = vec2(1.0);
        v_at = vec3(0.0, 0.0, 1.0);
        return;
    }
    if (near_a <= 0.0) {
        float t = min(near_a / (near_a - near_b) + 1e-4, 1.0);
        a = mix(a, b, t);
        v_start = mix(a_start, a_end, t);
        v_values.x = mix(v_values.x, v_values.z, t);
    } else if (near_b <= 0.0) {
        float t = min(near_b / (near_b - near_a) + 1e-4, 1.0);
        b = mix(b, a, t);
        v_end = mix(a_end, a_start, t);
        v_values.z = mix(v_values.z, v_values.x, t);
    }
    vec2 from = (a.xy / a.w * 0.5 + 0.5) * u_viewport;
    vec2 to = (b.xy / b.w * 0.5 + 0.5) * u_viewport;
    vec2 along = to - from;
    float size = length(along);
    along = size > 1e-4 ? along / size : vec2(1.0, 0.0);
    vec2 across = vec2(-along.y, along.x);
    // Room for the round end and its soft edge.
    float reach = u_radius + 1.0;
    vec4 end = a_corner.x < 0.5 ? a : b;
    vec2 at = (a_corner.x < 0.5 ? from - along * reach : to + along * reach)
        + across * a_corner.y * reach;
    v_ends = vec4(from, to);
    v_depths = vec2(a.w, b.w);
    v_at = vec3(at * end.w, end.w);
    gl_Position = vec4((at / u_viewport * 2.0 - 1.0) * end.w, end.zw);
}
