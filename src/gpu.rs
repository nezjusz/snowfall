//! Direct3D 11 drawing into a transparent DirectComposition surface.

use crate::sim::{Flake, Sim, MAX_FLAKES};
use std::mem::size_of;
use windows::core::{s, Interface, Result, PCSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

const SHADERS: &str = include_str!("shaders.hlsl");

pub struct Gpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    dcomp: IDCompositionDevice,
    flake_vs: ID3D11VertexShader,
    flake_ps: ID3D11PixelShader,
    flake_layout: ID3D11InputLayout,
    pile_vs: ID3D11VertexShader,
    pile_ps: ID3D11PixelShader,
    pile_layout: ID3D11InputLayout,
    flakes: ID3D11Buffer,
}

/// Room for every pile's columns, as a multiple of the ground's.
const PILE_ROOM: usize = 12;

pub struct Surface {
    swap: IDXGISwapChain2,
    /// Signalled when the screen is ready for another frame.
    pub ready: HANDLE,
    room: usize,
    rtv: ID3D11RenderTargetView,
    heights: ID3D11Buffer,
    scene: ID3D11Buffer,
    w: u32,
    h: u32,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.ready);
        }
    }
}

fn compile(entry: PCSTR, model: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    unsafe {
        D3DCompile(
            SHADERS.as_ptr() as _,
            SHADERS.len(),
            None,
            None,
            None,
            entry,
            model,
            0,
            0,
            &mut code,
            None,
        )?;
    }
    Ok(code.unwrap())
}

fn bytes(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as _, b.GetBufferSize()) }
}

fn attribute(name: PCSTR, format: DXGI_FORMAT, offset: u32) -> D3D11_INPUT_ELEMENT_DESC {
    D3D11_INPUT_ELEMENT_DESC {
        SemanticName: name,
        SemanticIndex: 0,
        Format: format,
        InputSlot: 0,
        AlignedByteOffset: offset,
        InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
        InstanceDataStepRate: 1,
    }
}

impl Gpu {
    pub fn new() -> Result<Gpu> {
        unsafe {
            let mut device = None;
            let mut ctx = None;
            let mut result = Ok(());
            for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                result = D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut ctx),
                );
                if result.is_ok() {
                    break;
                }
            }
            result?;
            let (device, ctx): (ID3D11Device, ID3D11DeviceContext) =
                (device.unwrap(), ctx.unwrap());
            let dxgi: IDXGIDevice = device.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;

            let vs = |entry, desc: &[D3D11_INPUT_ELEMENT_DESC]| -> Result<_> {
                let code = compile(entry, s!("vs_4_0"))?;
                let (mut shader, mut layout) = (None, None);
                device.CreateVertexShader(bytes(&code), None, Some(&mut shader))?;
                device.CreateInputLayout(desc, bytes(&code), Some(&mut layout))?;
                Ok((shader.unwrap(), layout.unwrap()))
            };
            let ps = |entry| -> Result<_> {
                let code = compile(entry, s!("ps_4_0"))?;
                let mut shader = None;
                device.CreatePixelShader(bytes(&code), None, Some(&mut shader))?;
                Ok(shader.unwrap())
            };
            let (flake_vs, flake_layout) = vs(
                s!("flake_vs"),
                &[attribute(s!("FLAKE"), DXGI_FORMAT_R32G32B32A32_FLOAT, 0)],
            )?;
            // Each pile segment reads its own height and its neighbour's from the same buffer.
            let (pile_vs, pile_layout) = vs(
                s!("pile_vs"),
                &[
                    attribute(s!("HA"), DXGI_FORMAT_R32_FLOAT, 0),
                    attribute(s!("HB"), DXGI_FORMAT_R32_FLOAT, 4),
                ],
            )?;
            let (flake_ps, pile_ps) = (ps(s!("flake_ps"))?, ps(s!("pile_ps"))?);

            // State that never changes is set once.
            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;
            ctx.OMSetBlendState(blend.as_ref(), None, u32::MAX);
            let mut raster = None;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            ctx.RSSetState(raster.as_ref());
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);

            let flakes = buffer(
                &device,
                MAX_FLAKES * size_of::<Flake>(),
                D3D11_BIND_VERTEX_BUFFER,
            )?;
            Ok(Gpu {
                device,
                ctx,
                factory,
                dcomp,
                flake_vs,
                flake_ps,
                flake_layout,
                pile_vs,
                pile_ps,
                pile_layout,
                flakes,
            })
        }
    }

    pub fn surface(&self, hwnd: HWND, w: u32, h: u32, columns: usize) -> Result<Surface> {
        unsafe {
            let swap: IDXGISwapChain2 = self
                .factory
                .CreateSwapChainForComposition(
                    &self.device,
                    &DXGI_SWAP_CHAIN_DESC1 {
                        Width: w,
                        Height: h,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: 2,
                        Scaling: DXGI_SCALING_STRETCH,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                        Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
                        ..Default::default()
                    },
                    None,
                )?
                .cast()?;
            swap.SetMaximumFrameLatency(1)?;
            let back: ID3D11Texture2D = swap.GetBuffer(0)?;
            let mut rtv = None;
            self.device
                .CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            let target = self.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = self.dcomp.CreateVisual()?;
            visual.SetContent(&swap)?;
            target.SetRoot(&visual)?;
            self.dcomp.Commit()?;
            Ok(Surface {
                ready: swap.GetFrameLatencyWaitableObject(),
                room: columns * PILE_ROOM,
                swap,
                rtv: rtv.unwrap(),
                heights: buffer(
                    &self.device,
                    columns * PILE_ROOM * 4,
                    D3D11_BIND_VERTEX_BUFFER,
                )?,
                scene: buffer(&self.device, 32, D3D11_BIND_CONSTANT_BUFFER)?,
                w,
                h,
                _target: target,
                _visual: visual,
            })
        }
    }

    fn upload<T>(&self, buf: &ID3D11Buffer, data: &[T]) -> Result<()> {
        unsafe {
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx
                .Map(buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), map.pData as *mut T, data.len());
            self.ctx.Unmap(buf, 0);
        }
        Ok(())
    }

    fn quads(&self, buf: &ID3D11Buffer, stride: u32, count: usize, first: usize) {
        unsafe {
            self.ctx
                .IASetVertexBuffers(0, 1, Some(&Some(buf.clone())), Some(&stride), Some(&0));
            self.ctx.DrawInstanced(4, count as u32, 0, first as u32);
        }
    }

    /// `vsync` is how many screen refreshes this frame lasts, or 0 to not wait for the screen.
    pub fn draw(&self, t: &Surface, sim: &Sim, vsync: u32, columns: &mut Vec<f32>) -> Result<()> {
        unsafe {
            let c = &self.ctx;
            c.OMSetRenderTargets(Some(&[Some(t.rtv.clone())]), None);
            c.ClearRenderTargetView(&t.rtv, &[0.0; 4]);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: t.w as f32,
                Height: t.h as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            let scene = |ground: f32, left: f32| {
                self.upload(
                    &t.scene,
                    &[
                        t.w as f32, t.h as f32, sim.cell, ground, left, 0.0, 0.0, 0.0,
                    ],
                )
            };
            scene(0.0, 0.0)?;
            c.VSSetConstantBuffers(0, Some(&[Some(t.scene.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(t.scene.clone())]));
            // All piles share one upload.
            columns.clear();
            for p in sim.piles.iter().filter(|p| p.present) {
                if columns.len() + p.heights.len() <= t.room {
                    columns.extend_from_slice(&p.heights);
                }
            }
            if !columns.is_empty() {
                self.upload(&t.heights, columns)?;
                c.IASetInputLayout(&self.pile_layout);
                c.VSSetShader(&self.pile_vs, None);
                c.PSSetShader(&self.pile_ps, None);
                let mut first = 0;
                for p in sim.piles.iter().filter(|p| p.present) {
                    let n = p.heights.len();
                    if first + n <= t.room {
                        scene(p.base, p.x)?;
                        self.quads(&t.heights, 4, n - 1, first);
                        first += n;
                    }
                }
            }
            if !sim.flakes.is_empty() {
                self.upload(&self.flakes, &sim.flakes)?;
                c.IASetInputLayout(&self.flake_layout);
                c.VSSetShader(&self.flake_vs, None);
                c.PSSetShader(&self.flake_ps, None);
                self.quads(&self.flakes, size_of::<Flake>() as u32, sim.flakes.len(), 0);
            }
            t.swap.Present(vsync, DXGI_PRESENT(0)).ok()
        }
    }
}

fn buffer(device: &ID3D11Device, size: usize, bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: size as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut buf = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buf))? };
    Ok(buf.unwrap())
}
