// What arrows and lines share.
// A colour for all when its alpha is 1.
uniform vec4 u_flat;
// Half-spaces: a point is kept where dot(plane, vec4(point, 1)) is not negative in each.
uniform vec4 u_clip[2];

// The one test of what is cut away. vectors::pick::Sight::keeps is the same.
bool kept(vec3 world) {
    vec4 p = vec4(world, 1.0);
    return dot(u_clip[0], p) >= 0.0 && dot(u_clip[1], p) >= 0.0;
}

// What has no data is drawn all the same, with the sign of the list of gaps.
vec3 vectorColor(float value, int why) {
    if (u_flat.a > 0.5) return u_flat.rgb;
    return why == VALID ? scaleColor(settled(value)) : noValueColor(why == MISSING ? NO_DATA : why);
}
