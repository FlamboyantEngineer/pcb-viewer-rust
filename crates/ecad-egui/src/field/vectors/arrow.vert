// One arrow from the shared mesh: a cylinder with a cone, both of 8 sides.
// Around the axis, then where along it (tail, neck, tip) and how wide (axis, shaft, head).
in vec4 a_corner;
in vec3 a_from;
in vec3 a_vector;
// The magnitude, then why it has none.
in vec2 a_value;
uniform mat4 u_vp;
// Towards the viewer: from every point to the eye, or one direction when w is 0.
uniform vec4 u_eye;
// Millimetres of a pixel where w is 1.
uniform float u_pixel;
uniform float u_lift;
// Pixels by which the outline is wider than the arrow.
uniform float u_grow;
uniform float u_head;
// Pixels that every arrow is long, with a_from in the middle; 0 for the length it has.
uniform float u_fixed;
uniform float u_density;
out vec3 v_world;
flat out vec2 v_value;

void main() {
    float size = length(a_vector);
    vec3 axis = a_vector / size;
    float pixel = u_pixel * max((u_vp * vec4(a_from, 1.0)).w, 0.0);
    vec3 from = a_from;
    if (u_fixed > 0.0) {
        size = u_fixed * pixel;
        from -= axis * size * 0.5;
    }
    vec3 side = normalize(cross(axis, abs(axis.z) < 0.9 ? vec3(0.0, 0.0, 1.0) : vec3(1.0, 0.0, 0.0)));
    vec3 up = cross(axis, side);
    // Still seen as an arrow from afar.
    float shaft = max(0.035 * size, 0.7 * u_density * pixel);
    float head = u_head > 0.0 ? max(0.11 * size, 2.2 * u_density * pixel) : shaft;
    if (u_fixed > 0.0) head = 0.35 * size;
    float grow = u_grow * pixel;
    float point = grow * min(sqrt(1.0 + pow(u_head * size / head, 2.0)), 3.0);
    float along = a_corner.z < 0.5 ? -grow
        : a_corner.z < 1.5 ? size * (1.0 - u_head) - grow
        : size + point;
    float width = a_corner.w < 0.5 ? 0.0 : (a_corner.w < 1.5 ? shaft : head) + grow;
    if (a_corner.w > 1.5) {
        // The cone keeps its slope, so the outline is as wide at its foot as elsewhere.
        width += grow * head / max(u_head * size, head);
    }
    v_world = from + axis * along + (side * a_corner.x + up * a_corner.y) * width;
    v_value = a_value;
    gl_Position = placed(v_world);
}
