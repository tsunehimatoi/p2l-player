cbuffer RootParams : register(b0) {
    float4 u_params;
};
Texture2D<float4> u_tex : register(t0);
SamplerState u_samp : register(s0);

struct UiIn {
    float2 pos : POSITION;
    float2 uv  : TEXCOORD0;
    float4 col : COLOR0;
};
struct UiOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
    float4 col : COLOR0;
};

UiOut vs_ui(UiIn i) {
    UiOut o;
    float2 ndc = float2(
        2.0 * i.pos.x / max(u_params.x, 1.0) - 1.0,
        1.0 - 2.0 * i.pos.y / max(u_params.y, 1.0)
    );
    o.pos = float4(ndc, 0.0, 1.0);
    o.uv = i.uv;
    o.col = i.col;
    return o;
}

float4 ps_ui(UiOut i) : SV_Target {
    float4 c = saturate(u_tex.Sample(u_samp, i.uv) * i.col);
    c.rgb = min(c.rgb, c.a);
    return c;
}

struct QuadOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

QuadOut vs_quad(uint vid : SV_VertexID) {
    float2 p = float2((vid == 1) ? 3.0 : -1.0, (vid == 2) ? -3.0 : 1.0);
    float2 uv = float2((vid == 1) ? 2.0 : 0.0, (vid == 2) ? 2.0 : 0.0);
    QuadOut o;
    o.pos = float4(p, 0.0, 1.0);
    o.uv = uv;
    return o;
}

float4 ps_blit(QuadOut i) : SV_Target {
    float2 uv = u_params.zw + i.uv * u_params.xy;
    float4 c = saturate(u_tex.Sample(u_samp, uv));
    // Guarantee strictly valid premultiplied alpha (rgb <= a) for DirectComposition DWM blending,
    // including additive Live2D layers over transparent desktop pixels.
    c.a = max(c.a, max(c.r, max(c.g, c.b)));
    return c;
}

float4 ps_checker(QuadOut i) : SV_Target {
    float2 cell = floor(i.pos.xy / max(u_params.z, 4.0));
    float parity = fmod(cell.x + cell.y, 2.0);
    float3 dark_a = float3(0.1882, 0.1961, 0.2118);
    float3 dark_b = float3(0.2275, 0.2392, 0.2588);
    float3 light_a = float3(0.8706, 0.8824, 0.9020);
    float3 light_b = float3(0.9255, 0.9333, 0.9451);
    float3 a = (u_params.w > 0.5) ? dark_a : light_a;
    float3 b = (u_params.w > 0.5) ? dark_b : light_b;
    return float4(lerp(a, b, parity), 1.0);
}
