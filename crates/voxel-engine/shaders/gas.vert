#version 460
// A puff of gas is drawn by a triangle over the whole picture (cut down
// to where the puff can show by the scissor): see gas.frag.

void main() {
    vec2 at = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2);
    gl_Position = vec4(at * 2.0 - 1.0, 0.0, 1.0);
}
