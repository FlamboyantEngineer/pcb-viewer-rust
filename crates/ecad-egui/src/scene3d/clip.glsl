// The planes of a clip, for each its normal and a point of it: a point in front of either is taken away.
// Zeros take nothing. Set from Clip::equations; Clip::removes is the same test for picking.
uniform vec4 u_clip[4];

bool clipped(vec3 p) {
    // From a point of the plane, as single precision is coarse far from the origin.
    float front = max(dot(u_clip[0].xyz, p - u_clip[1].xyz), dot(u_clip[2].xyz, p - u_clip[3].xyz));
    // Clip::slack: a surface in the plane stays.
    vec3 far = abs(p);
    return front > max(1e-4, 4e-7 * max(far.x, max(far.y, far.z)));
}
