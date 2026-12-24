in vec3 v_world;
flat in vec2 v_value;
out vec4 out_color;

void main() {
    if (!kept(v_world)) discard;
    out_color = vec4(vectorColor(v_value.x, int(v_value.y + 0.5)), 1.0);
}
