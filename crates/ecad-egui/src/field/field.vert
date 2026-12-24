in vec3 a_pos;
// The value, then whether it is masked, missing or not a number.
in float a_value;
in vec3 a_none;
uniform mat4 u_vp;
uniform mat4 u_model;
// The same arithmetic as scene.vert: the field must have exactly the depth of the surface it is on.
invariant gl_Position;
out vec3 v_position;
out float v_value;
out vec3 v_none;

void main() {
    vec4 world = u_model * vec4(a_pos, 1.0);
    v_position = world.xyz;
    v_value = a_value;
    v_none = a_none;
    gl_Position = u_vp * world;
}
