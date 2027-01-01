in vec3 v_normal;
in vec3 v_position;
in vec3 v_own;
in vec3 v_own_normal;
// The colour with how much of the mesh is seen, and how metallic and how rough it is with the size of a
// pattern on its surface: in the unit of the mesh or, on cut faces and interfaces, in millimetres of the
// scene.
flat in vec4 v_color;
flat in vec3 v_finish;
// A highlight over the mesh: its colour and how much of it there is.
flat in vec4 v_light;
uniform vec3 u_emissive;
// A highlighted net's colour and strength; the background and how far to fade toward it.
uniform vec4 u_tint;
uniform vec4 u_fade;
uniform vec3 u_view;
uniform vec3 u_eye;
uniform int u_surface;
// The width in pixels of the gaps that let a field show through a highlight; 0 without gaps.
uniform float u_gaps;
// What is known of the material (Sign in material/look.rs); 0 for a plain colour.
uniform int u_pattern;
// The way across the lines of the hatch of a cut face, one unit long.
uniform vec2 u_lean;
out vec4 out_color;

const int MODEL = 0;
const int LAMINATE = 1;
const int COPPER = 2;
const int MASK = 3;
const int COVERED_COPPER = 4;
const int GOLD = 5;
const int TIN = 6;
const int SILKSCREEN = 7;
const int SOLDER_PASTE = 8;
const int FLEX_LAMINATE = 9;
const int VIA_FILL = 10;
const int CUT = 11;

const float TAU = 6.28318530718;

// Component and selection colours have their own lighting and emission.
vec3 modelColor(vec3 n, vec3 own, vec3 emissive) {
    if (dot(n, u_view) > 0.0) { n = -n; }
    vec3 l1 = normalize(vec3(0.4, -0.5, 0.9));
    vec3 l2 = normalize(vec3(-0.6, 0.4, 0.3));
    float d = 0.35 + 0.55 * max(dot(n, l1), 0.0) + 0.2 * max(dot(n, l2), 0.0);
    vec3 h = normalize(l1 - u_view);
    float s = pow(max(dot(n, h), 0.0), 32.0) * 0.25;
    vec3 c = own * d + vec3(s);
    if (emissive.r > 0.0) {
        vec3 diffuse = pow(own, vec3(2.2)) * d;
        vec3 emission = pow(emissive, vec3(2.2));
        c = pow(diffuse + emission + vec3(s * 0.02), vec3(1.0 / 2.2));
    }
    return c;
}

vec3 linearRGB(vec3 c) {
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c));
}

vec3 displayRGB(vec3 c) {
    c = clamp(c, 0.0, 1.0);
    return mix(12.92 * c, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c));
}

// Distances are millimetres throughout. Fade the grain before its period
// approaches two pixels, including when the camera grazes a board edge.
float detail(float pixelsize, float cycles) {
    return 1.0 - smoothstep(0.18, 0.48, pixelsize * cycles);
}

vec3 hash3(vec2 cell) {
    vec3 p = fract(cell.xyx * vec3(0.1031, 0.1030, 0.0973));
    p += dot(p, p.yzx + 33.33);
    return fract((p.xxy + p.yxx) * p.zyx) - 0.5;
}

vec3 grain(vec2 p, float pixelsize, vec2 frequency) {
    float weight = detail(pixelsize, max(frequency.x, frequency.y));
    if (weight <= 0.0) return vec3(0.0);
    vec2 q = p * frequency;
    vec2 cell = floor(q);
    vec2 u = fract(q);
    u = u * u * (3.0 - 2.0 * u);
    vec3 a = mix(hash3(cell), hash3(cell + vec2(1, 0)), u.x);
    vec3 b = mix(hash3(cell + vec2(0, 1)), hash3(cell + vec2(1)), u.x);
    return weight * mix(a, b, u.y);
}

// Adjacent bundles alternate over and under. Finer strands follow the top
// bundle. The cut edge shows the ends of the laminated plies.
float weave(vec3 p, float pixelsize, float face) {
    vec2 q = p.xy * vec2(1.68, 1.94);
    vec2 bundle = cos(TAU * q);
    float over = 0.5 + 0.5 * cos(0.5 * TAU * q.x) * cos(0.5 * TAU * q.y);
    float yarn = mix(bundle.x, bundle.y, over) * detail(pixelsize, 1.94);
    vec2 threads = cos(TAU * 10.0 * q);
    float strand = mix(threads.x, threads.y, over) * detail(pixelsize, 19.4);
    float plies = cos(TAU * 5.8 * p.z) * detail(pixelsize, 5.8);
    return mix(plies, yarn + 0.35 * strand, face);
}

// Two wide reflected light panels and a narrow strip give conductors a
// travelling highlight. Rough finishes blur and attenuate the reflection.
float studio(vec3 ray, float roughness) {
    float blur = 0.04 + 0.44 * roughness * roughness;
    float key = abs(dot(ray.xy, vec2(0.8944, 0.4472)) - 0.37);
    float fill = abs(dot(ray.xy, vec2(-0.28, 0.96)) - 0.54);
    float strip = abs(dot(ray.xy, vec2(0.96, -0.28)) + 0.67);
    float light = 0.75 * (1.0 - smoothstep(0.055, 0.155 + blur, key))
                + 0.38 * (1.0 - smoothstep(0.12, 0.28 + blur, fill))
                + 1.05 * (1.0 - smoothstep(0.01, 0.055 + blur, strip));
    return light * (1.0 - 0.78 * roughness);
}

vec3 boardColor(vec3 n, float pixelsize) {
    vec3 view = normalize(u_eye - v_position);
    if (dot(n, view) < 0.0) n = -n;
    float face = abs(n.z);
    // Project side grain onto the cut edge instead of stretching face grain.
    vec2 uv = face > 0.5 ? v_position.xy :
              vec2(abs(n.x) > abs(n.y) ? v_position.y : v_position.x, v_position.z);
    vec3 tangent = normalize(cross(face > 0.5 ? vec3(0,1,0) : vec3(0,0,1), n));
    vec3 bitangent = cross(n, tangent);
    vec3 base = linearRGB(v_color.rgb);
    float roughness = clamp(v_finish.y, 0.16, 0.92);
    float metal = clamp(v_finish.x, 0.0, 1.0);
    vec2 slope = vec2(0.0);
    float sheen = 1.0;

    if (u_surface == LAMINATE) {
        float fibre = weave(v_position, pixelsize, face);
        vec3 resin = grain(uv, pixelsize, vec2(11.0));
        base *= 0.98 + 0.105 * fibre + 0.08 * resin.x;
        slope = 0.045 * resin.yz;
        roughness = max(0.68, roughness);
        sheen = 0.40;
    } else if (u_surface == FLEX_LAMINATE) {
        // Smooth film without the rigid core's woven glass texture.
        vec3 film = grain(uv, pixelsize, vec2(9.0));
        base *= 1.0 + 0.025 * film.x;
        slope = 0.018 * film.yz;
        sheen = 0.33;
    } else if (u_surface == MASK || u_surface == COVERED_COPPER) {
        bool covered = u_surface == COVERED_COPPER;
        vec3 peel = grain(uv, pixelsize, vec2(8.0));
        float fibre = covered ? 0.0 : weave(v_position, pixelsize, face);
        // The material already specifies the colour of mask over copper.
        base *= 1.0 + 0.026 * fibre + 0.038 * peel.x;
        slope = (covered ? 0.033 : 0.050) * peel.yz;
        roughness = clamp(roughness - (covered ? 0.025 : 0.0), 0.27, 0.62);
        metal = 0.0;
        sheen = covered ? 0.84 : 0.68;
    } else if (u_surface == SILKSCREEN) {
        vec3 ink = grain(uv, pixelsize, vec2(22.0));
        base *= 1.0 + 0.078 * ink.x;
        slope = 0.090 * ink.yz;
        roughness = max(0.68, roughness);
        sheen = 0.35;
    } else {
        // Foil has a rolling direction. Plated finishes are finer and more
        // isotropic, and unreflowed solder has a coarser granular surface.
        vec3 grit = grain(uv, pixelsize, u_surface == COPPER ? vec2(2.8, 26.0) : vec2(19.0));
        if (u_surface == COPPER) {
            roughness = clamp(roughness, 0.23, 0.48);
            metal = max(0.93, metal);
            slope = vec2(0.024, 0.098) * grit.yz;
            base *= 1.0 + 0.10 * grit.x;
        } else if (u_surface == GOLD) {
            roughness = clamp(roughness, 0.16, 0.27);
            metal = max(0.97, metal);
            slope = 0.034 * grit.yz;
            base *= 1.0 + 0.040 * grit.x;
        } else if (u_surface == TIN) {
            roughness = max(0.42, roughness);
            metal = max(0.89, metal);
            slope = 0.085 * grit.yz;
            base *= 1.0 + 0.090 * grit.x;
        } else if (u_surface == SOLDER_PASTE) {
            roughness = max(0.62, roughness);
            slope = 0.15 * grit.yz;
            base *= 1.0 + 0.21 * grit.x;
        } else if (u_surface == VIA_FILL) {
            // Ground flat, so smoother than paste but without a gloss.
            roughness = max(0.65, roughness);
            slope = 0.04 * grit.yz;
            base *= 1.0 + 0.05 * grit.x;
        }
    }

    n = normalize(n + slope.x * tangent + slope.y * bitangent);
    vec3 ray = reflect(-view, n);
    float grazing = 1.0 - clamp(dot(n, view), 0.0, 1.0);
    float fresnel = grazing * grazing * grazing * grazing * grazing;
    vec3 f0 = mix(vec3(0.04), base, metal);
    vec3 reflection = mix(f0, vec3(1.0), fresnel * (1.0 - 0.55 * roughness));
    float panels = studio(ray, roughness);
    // Symmetric top and bottom illumination keeps both board faces legible.
    float diffuse = 0.58 + 0.43 * abs(n.z) + 0.18 * n.x - 0.13 * n.y;
    // The many small faces of a component need darker surroundings than a flat board to look like metal.
    float around = u_surface == MODEL ? 0.26 + 0.44 * abs(ray.z) : 0.57 + 0.41 * abs(ray.z);
    float environment = mix(0.055, around, metal) + sheen * panels;
    vec3 color = base * (1.0 - metal) * (1.0 - reflection) * diffuse
               + reflection * environment;
    // Roll off bright metal highlights gently while retaining their hue.
    float peak = max(color.r, max(color.g, color.b));
    if (peak > 0.88) {
        color *= (1.0 - 0.12 / (1.0 + (peak - 0.88) / 0.12)) / peak;
    }
    return displayRGB(color);
}

// Where a point is on its surface, in patterns: along the two axes that the surface faces least. The
// small differences keep a face at 45 degrees from changing between two of them.
vec2 onSurface(vec3 p, vec3 n) {
    vec3 facing = abs(n) * vec3(1.0, 1.001, 1.002);
    vec2 at = facing.z >= max(facing.x, facing.y) ? p.xy : facing.y >= facing.x ? p.xz : p.yz;
    return at / max(v_finish.z, 1e-6);
}

// How much of a pixel lies in a band around the middle of each unit. Bands finer than the pixels
// become their mean, so that nothing flickers from afar.
float band(float x, float width) {
    float pixel = max(fwidth(x), 1e-6);
    float cover = clamp((0.5 * width - abs(fract(x) - 0.5)) / pixel + 0.5, 0.0, 1.0);
    return mix(cover, width, smoothstep(0.3, 0.7, pixel));
}

float dots(vec2 at, float radius) {
    float pixel = max(max(fwidth(at.x), fwidth(at.y)), 1e-6);
    float cover = clamp((radius - length(fract(at) - 0.5)) / pixel + 0.5, 0.0, 1.0);
    return mix(cover, 0.5 * TAU * radius * radius, smoothstep(0.3, 0.7, pixel));
}

// A cut face is flat, without light, and hatched as in a section drawing, each part its own way. The
// lines are dark on a light face and light on a dark one. They count in the coordinates of the plane,
// which those of the mesh are: at every angle of the plane they lie equally far apart.
vec3 cutColor(vec3 own) {
    float along = dot(v_own.xy, u_lean) / max(v_finish.z, 1e-6);
    float light = dot(own, vec3(0.2126, 0.7152, 0.0722));
    vec3 ink = light > 0.42 ? 0.22 * own : mix(own, vec3(1.0), 0.62);
    return mix(own, ink, band(along, 0.2));
}

const int ESTIMATED = 1;
const int MISSING = 2;
const int CONFLICTING = 3;
const int STALE = 4;
const int FIRST_SIDE = 5;
const int SECOND_SIDE = 6;

// Signs that lie on the surface as a print does, lit as it is.
vec3 signed(vec3 color, vec3 n) {
    vec2 at = onSurface(v_own, v_own_normal);
    float light = dot(v_color.rgb, vec3(0.2126, 0.7152, 0.0722));
    float shade = 0.6 + 0.4 * abs(dot(n, u_view));
    vec3 ink = vec3(light > 0.45 ? 0.08 : 0.92);
    float cover = 0.0;
    if (u_pattern == ESTIMATED) {
        cover = dots(at, 0.23);
    } else if (u_pattern == MISSING) {
        ink = vec3(0.26);
        cover = band(0.7 * (at.x + at.y), 0.3);
    } else if (u_pattern == CONFLICTING) {
        ink = vec3(0.82, 0.10, 0.18);
        cover = max(band(0.7 * (at.x + at.y), 0.22), band(0.7 * (at.x - at.y), 0.22));
    } else if (u_pattern == STALE) {
        ink = vec3(1.0, 0.74, 0.18);
        float row = floor(at.y * 1.5);
        // Every other row starts half a dash later.
        float along = abs(fract(0.75 * at.x + 0.5 * mod(row, 2.0)) - 0.5);
        float pixel = max(0.75 * fwidth(at.x), 1e-6);
        float dash = clamp((0.3 - along) / pixel + 0.5, 0.0, 1.0);
        cover = band(at.y * 1.5, 0.36) * mix(dash, 0.6, smoothstep(0.3, 0.7, pixel));
    }
    return mix(color, ink * shade, cover);
}

void main() {
    // The two sides of an interface lie on each other: each leaves every other stripe to the other.
    if (u_pattern >= FIRST_SIDE) {
        vec2 at = onSurface(v_position, v_normal);
        float stripe = fract(at.x + at.y);
        if ((stripe < 0.5) != (u_pattern == FIRST_SIDE)) discard;
    }
    if (u_gaps > 0.0 && fract((gl_FragCoord.x + gl_FragCoord.y) / (3.0 * u_gaps)) > 0.34) discard;
    vec3 n = normalize(v_normal);
    float pixelsize = max(length(dFdx(v_position)), length(dFdy(v_position)));
    if (clipped(v_position)) discard;
    // The metal of a component reflects as that of a board does, unless it shines itself to be found.
    bool plain = u_surface == MODEL && (v_finish.x < 0.5 || u_emissive.r > 0.0);
    vec3 color = plain ? modelColor(n, v_color.rgb, u_emissive) : u_surface == CUT ? cutColor(v_color.rgb) : boardColor(n, pixelsize);
    if (u_pattern > 0 && u_surface == MODEL) color = signed(color, n);
    if (u_tint.a > 0.0) {
        // Keep the surface's light and shade under the net's colour.
        float shade = dot(color, vec3(0.2126, 0.7152, 0.0722));
        color = mix(color, u_tint.rgb * (0.62 + 0.55 * shade), u_tint.a);
    }
    color = mix(color, u_fade.rgb, u_fade.a);
    // egui's blend function expects premultiplied display colours.
    out_color = vec4(color * v_color.a, v_color.a);
    if (v_light.a > 0.0) {
        // Blended as a second surface at the same place would be.
        vec3 light = u_surface == CUT ? cutColor(v_light.rgb) : modelColor(n, v_light.rgb, vec3(0.0));
        light = mix(light, u_fade.rgb, u_fade.a);
        out_color = mix(out_color, vec4(light, 1.0), v_light.a);
    }
}
