// VK Fast: how letters are read from their textures.
//
// 1. Dark letters without the thickening of light ones. The font atlas holds
//    2c - c * c of each letter's coverage c, which makes light text on a dark
//    page look right (FontColorTransferFunction). On dark text it turns the
//    soft edges almost solid: letters look fat and jagged. The atlas is one for
//    all text, so the coverage is brought back here, by the colour of the
//    text. Whole pixels (shapes, pictures) are left as they are.
//
// 2. Large pictures of text that are drawn smaller than they are, marked by
//    texture coordinates that begin at 2 instead of 0 (the texture repeats). Each pixel gets the mean
//    of all of the picture that it covers, so that a stem is as heavy wherever
//    between the pixels it falls, and does not change as the text grows.
#ifdef GL_ES
    #if defined(GL_FRAGMENT_PRECISION_HIGH) && GL_FRAGMENT_PRECISION_HIGH == 1
        precision highp float;
    #else
        precision mediump float;
    #endif
#endif

vec4 vk_dark_text(vec4 texel, vec4 color) {
    if (texel.a <= 0.0 || color.a <= 0.0) {
        return texel;
    }
    float light = dot(color.rgb, vec3(0.299, 0.587, 0.114)) / color.a;
    float dark = 1.0 - smoothstep(0.18, 0.34, light);
    float coverage = 1.0 - sqrt(max(1.0 - texel.a, 0.0));
    return texel * mix(1.0, coverage / texel.a, dark);
}

// The vertex shader gets this too, and has no derivatives; only the other one
// is told of dithering.
#if NEW_SHADER_INTERFACE && defined(DITHERING)
vec4 vk_text(sampler2D image, vec2 at, vec4 color) {
    vec2 right = dFdx(at) * 0.25;
    vec2 down = dFdy(at) * 0.25;
    if (at.x < 1.5) {
        return vk_dark_text(texture(image, at), color);
    }
    vec2 first = at - 1.5 * (right + down);
    vec4 sum = vec4(0.0);
    for (int row = 0; row < 4; row++) {
        for (int column = 0; column < 4; column++) {
            sum += textureLod(image, first + float(column) * right + float(row) * down, 0.0);
        }
    }
    return sum / 16.0;
}
#endif

// egui's shader, which follows, reads its texture once, by these names.
#if NEW_SHADER_INTERFACE
    #define texture(image, at) vk_text(image, at, v_rgba_in_gamma)
#else
    #define texture2D(image, at) vk_dark_text(texture2D(image, at), v_rgba_in_gamma)
#endif
