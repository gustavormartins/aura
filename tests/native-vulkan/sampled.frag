// SPDX-License-Identifier: GPL-3.0-or-later
#version 450
layout(set=0,binding=0) uniform sampler2D tex;
layout(location=0) out vec4 color;
void main() {
    float level = gl_FragCoord.x < 5.0 ? 0.0 : (gl_FragCoord.x < 10.0 ? 1.0 : 2.0);
    color = textureLod(tex, vec2(0.625), level);
}
