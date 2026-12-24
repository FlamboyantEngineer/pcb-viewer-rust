// The planes of a clip as normal and distance: a point in front of either is taken away. Zeros
// take nothing. Set from Clip::equations; Clip::removes is the same test for picking.
uniform vec4 u_clip[2];

bool clipped(vec3 p) {
    vec4 at = vec4(p, 1.0);
    // Clip::SLACK: a surface in the plane stays.
    return max(dot(u_clip[0], at), dot(u_clip[1], at)) > 1e-4;
}
