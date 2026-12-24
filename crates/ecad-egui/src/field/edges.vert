in vec3 a_pos;
// Which corner of its triangle it is, plus 4, 8 and 16 for the edges that no other triangle has.
in float a_corner;
uniform mat4 u_vp;
uniform mat4 u_model;
// The same arithmetic as field.vert: the edges must have exactly the depth of their triangles.
invariant gl_Position;
out vec3 v_position;
// How much each corner counts. 0 on the edge opposite to it.
out vec3 v_weights;
flat out int v_outer;

void main() {
    vec4 world = u_model * vec4(a_pos, 1.0);
    int code = int(a_corner + 0.5);
    int corner = code % 4;
    v_position = world.xyz;
    v_weights = vec3(corner == 0, corner == 1, corner == 2);
    v_outer = code / 4;
    gl_Position = u_vp * world;
}
