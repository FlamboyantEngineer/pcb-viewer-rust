in vec3 v_position;
in vec3 v_weights;
flat in int v_outer;
// Physical pixels for each point.
uniform float u_density;
// A negative ink requests the ordinary two-tone triangle edges.
uniform vec3 u_ink;
uniform vec3 u_accent;
out vec4 out_color;

void main() {
    vec3 dx = dFdx(v_weights);
    vec3 dy = dFdy(v_weights);
    if (clipped(v_position)) discard;
    vec3 change = max(sqrt(dx * dx + dy * dy), vec3(1e-9));
    vec3 away = v_weights / change;
    if (u_ink.x >= 0.0) {
        // The cell adapter supplied only polygon boundaries. An internal diagonal
        // has no bit, even when the section is an oblique hexagon.
        vec3 enabled = vec3((v_outer % 2) == 1, (v_outer / 2 % 2) == 1, (v_outer / 4 % 2) == 1);
        bool selected = v_outer >= 8;
        float width = (selected ? 2.6 : 0.8) * u_density;
        vec3 cover = enabled * clamp(width + 0.5 - away, 0.0, 1.0);
        float alpha = max(cover.x, max(cover.y, cover.z));
        if (alpha <= 0.004) discard;
        out_color = vec4((selected ? u_accent : u_ink) * alpha, alpha);
        return;
    }
    // Two triangles draw half an edge each. An edge of one alone is drawn by it in full.
    vec3 wide = vec3((v_outer % 2) == 1 ? 2.0 : 1.0, (v_outer / 2 % 2) == 1 ? 2.0 : 1.0,
                     (v_outer / 4 % 2) == 1 ? 2.0 : 1.0) * u_density;
    vec3 line = clamp(wide * 0.5 + 0.5 - away, 0.0, 1.0);
    vec3 shade = clamp(wide * 1.1 + 0.5 - away, 0.0, 1.0);
    float light = max(line.x, max(line.y, line.z));
    float dark = 0.55 * max(shade.x, max(shade.y, shade.z));
    // A triangle a few pixels wide would be all edge.
    float size = 1.0 / max(change.x, max(change.y, change.z)) / u_density;
    float seen = mix(0.12, 1.0, smoothstep(2.0, 8.0, size));
    float alpha = (light * 0.85 + dark * (1.0 - light * 0.85)) * seen;
    if (alpha <= 0.004) discard;
    out_color = vec4(vec3(light * 0.85 * seen), alpha);
}
