// Where a point is drawn: at its own place on the screen, with the depth of a point u_lift nearer
// to the viewer. So what lies on a surface is not lost in it.
vec4 place(mat4 vp, vec4 eye, float lift, vec3 world) {
    vec4 p = vp * vec4(world, 1.0);
    vec3 toward = eye.w == 0.0 ? eye.xyz : normalize(eye.xyz - world);
    vec4 q = vp * vec4(world + toward * lift, 1.0);
    if (p.w > 0.0 && q.w > 0.0) p.z = q.z / q.w * p.w;
    return p;
}
#define placed(world) place(u_vp, u_eye, u_lift, world)
