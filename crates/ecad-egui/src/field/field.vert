in vec3 a_pos;
// The two parts of what swings, or the value alone, then whether it is masked, missing or not a
// number.
in vec3 a_first;
in vec3 a_second;
in vec3 a_none;
uniform mat4 u_vp;
uniform mat4 u_model;
uniform highp int u_form;
uniform highp vec2 u_turn;
// The same arithmetic as scene.vert: the field must have exactly the depth of the surface it is on.
invariant gl_Position;
out vec3 v_position;
// Not worked out past the corners at the edge of a surface.
centroid out float v_value;
out vec3 v_none;

void main() {
    vec4 world = u_model * vec4(a_pos, 1.0);
    v_position = world.xyz;
    // Cycle::at. The parts of a vector count by its length.
    vec3 now = u_form == 0 ? a_first : a_first * u_turn.x + a_second * u_turn.y;
    v_value = u_form == 2 ? length(now) : now.x;
    v_none = a_none;
    gl_Position = u_vp * world;
}
