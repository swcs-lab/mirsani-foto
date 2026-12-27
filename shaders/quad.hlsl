// Textured quad shaders for mirsani foto (layered + DirectComposition paths).
// Vertex positions are supplied in normalized device coordinates.
// Texture coordinates map (0,0) to the top-left of the texture.
// `TEXCOORD1` carries a per-quad opacity multiplier that is applied to the
// premultiplied BGRA sample so both image opacity and overlays work without
// updating a constant buffer. Blending (ONE, INV_SRC_ALPHA) is configured in
// the D3D11 blend state.

struct VSInput
{
    float2 pos       : POSITION;
    float2 uv        : TEXCOORD0;
    float  opacity   : TEXCOORD1;
};

struct PSInput
{
    float4 pos       : SV_POSITION;
    float2 uv        : TEXCOORD0;
    float  opacity   : TEXCOORD1;
};

PSInput VSMain(VSInput input)
{
    PSInput output;
    output.pos = float4(input.pos, 0.0f, 1.0f);
    output.uv = input.uv;
    output.opacity = input.opacity;
    return output;
}

Texture2D<float4> g_texture : register(t0);
SamplerState g_sampler : register(s0);

float4 PSMain(PSInput input) : SV_TARGET
{
    float4 color = g_texture.Sample(g_sampler, input.uv);
    return color * input.opacity;
}
