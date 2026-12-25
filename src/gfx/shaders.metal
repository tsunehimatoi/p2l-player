#include <metal_stdlib>
using namespace metal;

struct UiVertex {
    float2 pos [[attribute(0)]];
    float2 uv  [[attribute(1)]];
    uchar4 col [[attribute(2)]];
};

struct UiOut {
    float4 pos [[position]];
    float2 uv;
    float4 col;
};

vertex UiOut vs_ui(UiVertex in [[stage_in]], constant float4 &u_params [[buffer(1)]]) {
    UiOut out;
    out.pos = float4(
        2.0 * in.pos.x / max(u_params.x, 1.0) - 1.0,
        1.0 - 2.0 * in.pos.y / max(u_params.y, 1.0),
        0.0,
        1.0
    );
    out.uv = in.uv;
    out.col = float4(in.col) / 255.0;
    return out;
}

fragment float4 ps_ui(UiOut in [[stage_in]], texture2d<float> tex [[texture(0)]], sampler samp [[sampler(0)]]) {
    float4 c = saturate(tex.sample(samp, in.uv) * in.col);
    c.rgb = min(c.rgb, c.a);
    return c;
}

struct QuadOut {
    float4 pos [[position]];
    float2 uv;
};

vertex QuadOut vs_quad(uint vid [[vertex_id]]) {
    float2 p = float2((vid == 1) ? 3.0 : -1.0, (vid == 2) ? -3.0 : 1.0);
    float2 uv = float2((vid == 1) ? 2.0 : 0.0, (vid == 2) ? 2.0 : 0.0);
    QuadOut out;
    out.pos = float4(p, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fragment float4 ps_blit(QuadOut in [[stage_in]], constant float4 &u_params [[buffer(0)]], texture2d<float> tex [[texture(0)]], sampler samp [[sampler(0)]]) {
    float2 uv = u_params.zw + in.uv * u_params.xy;
    float4 c = saturate(tex.sample(samp, uv));
    c.a = max(c.a, max(c.r, max(c.g, c.b)));
    return c;
}

fragment float4 ps_checker(QuadOut in [[stage_in]], constant float4 &u_params [[buffer(0)]]) {
    float2 cell = floor(in.pos.xy / max(u_params.z, 4.0));
    float parity = fmod(cell.x + cell.y, 2.0);
    float3 dark_a = float3(0.1882, 0.1961, 0.2118);
    float3 dark_b = float3(0.2275, 0.2392, 0.2588);
    float3 light_a = float3(0.8706, 0.8824, 0.9020);
    float3 light_b = float3(0.9255, 0.9333, 0.9451);
    float3 a = (u_params.w > 0.5) ? dark_a : light_a;
    float3 b = (u_params.w > 0.5) ? dark_b : light_b;
    return float4(mix(a, b, parity), 1.0);
}
