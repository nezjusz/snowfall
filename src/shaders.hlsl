cbuffer Scene : register(b0) { float2 screen; float cell; float ground; float left; float3 unused; };

float4 clip_pos(float2 p) {
    return float4(p.x / screen.x * 2 - 1, 1 - p.y / screen.y * 2, 0, 1);
}

struct FlakeOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; float alpha : TEXCOORD1; };

FlakeOut flake_vs(float4 flake : FLAKE, uint v : SV_VertexID) {
    float2 uv = (float2(v & 1, v >> 1) * 2 - 1) * 1.8;
    FlakeOut o;
    o.pos = clip_pos(flake.xy + uv * flake.z);
    o.uv = uv;
    o.alpha = flake.w;
    return o;
}

// White core with a faint blue halo, so flakes also show up on white windows.
float4 flake_ps(FlakeOut i) : SV_Target {
    float d = length(i.uv);
    float core = 1 - smoothstep(0.5, 1.0, d);
    float halo = (1 - smoothstep(0.6, 1.8, d)) * 0.32 * (1 - core);
    return float4(core.xxx + float3(0.30, 0.42, 0.62) * halo, core + halo) * i.alpha;
}

struct PileOut { float4 pos : SV_Position; float height : TEXCOORD0; float y : TEXCOORD1; };

PileOut pile_vs(float ha : HA, float hb : HB, uint v : SV_VertexID, uint n : SV_InstanceID) {
    PileOut o;
    o.height = (v & 1) ? hb : ha;
    o.y = (v >> 1) ? ground : ground - o.height - 2;
    o.pos = clip_pos(float2(left + (n + (v & 1)) * cell, o.y));
    return o;
}

float4 pile_ps(PileOut i) : SV_Target {
    float depth = i.y - (ground - i.height);
    float a = smoothstep(-1.5, 1.0, depth) * saturate(i.height / 4) * 0.97;
    float3 c = lerp(float3(1, 1, 1), float3(0.80, 0.87, 0.97), saturate(depth / 70));
    c = lerp(float3(0.62, 0.72, 0.87), c, smoothstep(0.0, 3.5, depth));
    return float4(c * a, a);
}
