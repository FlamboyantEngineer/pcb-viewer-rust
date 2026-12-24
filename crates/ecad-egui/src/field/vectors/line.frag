flat in vec4 v_ends;
flat in vec2 v_depths;
flat in vec3 v_start;
flat in vec3 v_end;
flat in vec4 v_values;
in vec3 v_at;
uniform float u_radius;
// Pixels covered less than this are left out.
uniform float u_least;
out vec4 out_color;

void main() {
    vec2 at = v_at.xy / v_at.z;
    vec2 along = v_ends.zw - v_ends.xy;
    float size = dot(along, along);
    float t = size > 1e-8 ? clamp(dot(at - v_ends.xy, along) / size, 0.0, 1.0) : 0.0;
    float alpha = clamp(u_radius + 0.5 - distance(at, v_ends.xy + along * t), 0.0, 1.0);
    // Even steps on the screen are not even steps along the line.
    float part = t * v_depths.x / (t * v_depths.x + (1.0 - t) * v_depths.y);
    if (alpha < u_least || !kept(mix(v_start, v_end, part))) discard;
    // Of two reasons the first in order, as ecad_field::blend has it.
    float first = part < 1.0 ? v_values.y : 0.0;
    float second = part > 0.0 ? v_values.w : 0.0;
    int why = int((min(first, second) > 0.0 ? min(first, second) : max(first, second)) + 0.5);
    out_color = vec4(vectorColor(mix(v_values.x, v_values.z, part), why) * alpha, alpha);
}
