// A piece of a line as a strip of the same width everywhere on the screen.
// Which end, and which side of the line.
in vec2 a_corner;
// The place, the magnitude and why it has none, at both ends. The mark of a sample has the direction
// across its surface and the distance to the next mark in place of the second.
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
uniform int u_marks;
// Millimetres of a pixel where w is 1.
uniform float u_pixel;
uniform float u_density;
flat out float v_radius;
flat out vec4 v_ends;
flat out vec2 v_depths;
flat out vec3 v_start;
flat out vec3 v_end;
flat out vec4 v_values;
// The place on the screen times w, and w: their quotient runs evenly over the screen.
out vec3 v_at;

// What lies behind the eye has no place on the screen.
void leaveOut() {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_ends = vec4(0.0);
    v_depths = vec2(1.0);
    v_at = vec3(0.0, 0.0, 1.0);
}

// The mark of a sample: round on the screen, with the depth of the plane of its surface. So it is not
// lost in its own surface at a low angle and does not come through another one close above it.
void mark() {
    vec4 p = u_vp * vec4(a_start, 1.0);
    float pixel = u_pixel * p.w;
    // vectors::Dot::half is the same.
    v_radius = u_radius + clamp(a_end_value.x * 0.38 / (pixel * u_density), 0.8, 3.0) * u_density;
    v_start = a_start;
    v_end = a_start;
    v_values = vec4(a_start_value, a_start_value);
    if (p.z + p.w <= 0.0) {
        leaveOut();
        return;
    }
    vec2 aside = vec2(a_corner.x * 2.0 - 1.0, a_corner.y) * (v_radius + 1.0);
    vec3 right = normalize(vec3(u_vp[0][0], u_vp[1][0], u_vp[2][0]));
    vec3 up = normalize(vec3(u_vp[0][1], u_vp[1][1], u_vp[2][1]));
    vec3 moved = (right * aside.x + up * aside.y) * pixel;
    vec3 toward = u_eye.w == 0.0 ? u_eye.xyz : normalize(u_eye.xyz - a_start);
    float facing = dot(toward, a_end);
    float ahead = abs(facing) < 1e-3 ? 0.0 : -dot(moved, a_end) / facing;
    // At an edge the side that is known may be the one turned away. The plane of the wall of a hole, seen
    // at a low angle, soon comes out of the board, so it is followed for little more than the size of the mark.
    float most = 1.5 * length(moved);
    ahead = clamp(ahead, facing > 0.0 ? -most : 0.0, most);
    // The surface can be drawn nearer by what its depth changes in a pixel.
    float slope = min(length(cross(toward, a_end)) / max(abs(facing), 1e-3), 4.0);
    vec4 end = place(u_vp, u_eye, u_lift + ahead + 1.25 * pixel * slope, a_start);
    vec2 centre = (p.xy / p.w * 0.5 + 0.5) * u_viewport;
    vec2 at = centre + aside;
    v_ends = vec4(centre, centre);
    v_depths = vec2(p.w);
    v_at = vec3(at * end.w, end.w);
    gl_Position = vec4((at / u_viewport * 2.0 - 1.0) * end.w, end.zw);
}

void main() {
    if (u_marks == 1) {
        mark();
        return;
    }
    v_radius = u_radius;
    vec4 a = placed(a_start);
    vec4 b = placed(a_end);
    v_start = a_start;
    v_end = a_end;
    v_values = vec4(a_start_value, a_end_value);
    float near_a = a.z + a.w;
    float near_b = b.z + b.w;
    if (near_a <= 0.0 && near_b <= 0.0) {
        leaveOut();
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
