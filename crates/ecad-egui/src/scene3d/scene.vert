in vec3 a_pos;
in vec3 a_normal;
uniform mat4 u_vp;
// What the copies of a mesh differ in, eight texels for each copy and 256 copies in a line (Draw::row in
// draw.rs), and the first copy of this draw call.
uniform highp sampler2D u_rows;
uniform int u_first;
// A field on the same surface is drawn at exactly this depth (field.vert).
invariant gl_Position;
out vec3 v_normal;
out vec3 v_position;
// The same in the frame of the mesh, where patterns lie: they move and turn with it.
out vec3 v_own;
out vec3 v_own_normal;
// The colour with how much of the mesh is seen, how metallic and how rough it is, and the size of its
// pattern.
flat out vec4 v_color;
flat out vec3 v_finish;
// A light over the mesh with how much of it there is.
flat out vec4 v_light;

vec4 texel(int copy, int i) {
    return texelFetch(u_rows, ivec2((copy % 256) * 8 + i, copy / 256), 0);
}

void main() {
    int copy = u_first + gl_InstanceID;
    vec4 x = texel(copy, 0);
    vec4 y = texel(copy, 1);
    vec4 z = texel(copy, 2);
    mat4 model = mat4(vec4(x.xyz, 0.0), vec4(y.xyz, 0.0), vec4(z.xyz, 0.0), vec4(texel(copy, 3).xyz, 1.0));
    mat3 turn = mat3(texel(copy, 4).xyz, texel(copy, 5).xyz, texel(copy, 6).xyz);
    vec4 world = model * vec4(a_pos, 1.0);
    v_position = world.xyz;
    v_own = a_pos;
    v_own_normal = a_normal;
    v_normal = turn * a_normal;
    v_color = texel(copy, 7);
    v_light = vec4(texel(copy, 4).w, texel(copy, 5).w, texel(copy, 6).w, texel(copy, 3).w);
    v_finish = vec3(x.w, y.w, z.w);
    gl_Position = u_vp * world;
}
