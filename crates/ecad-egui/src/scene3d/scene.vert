in vec3 a_pos;
in vec3 a_normal;
uniform mat4 u_vp;
uniform mat4 u_model;
uniform mat3 u_normal;
// A field on the same surface is drawn at exactly this depth (field.vert).
invariant gl_Position;
out vec3 v_normal;
out vec3 v_position;

void main() {
    vec4 world = u_model * vec4(a_pos, 1.0);
    v_position = world.xyz;
    v_normal = u_normal * a_normal;
    gl_Position = u_vp * world;
}
