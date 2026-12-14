#version 460
void main() {
    vec2 at = vec2((gl_VertexIndex<<1)&2,gl_VertexIndex&2);
    gl_Position = vec4(at*2.-1.,0.,1.);
}
