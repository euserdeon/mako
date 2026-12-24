//! A graphics card with something else to do, for the live tests: what a game or a heavy page does
//! to whoever draws beside it. In small pieces, so Windows still composes the desktop on time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIEWPORT, ID3D11Query,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::s;

use super::Gpu;
use crate::dock_glass::{blob_bytes, compile_source};

const HLSL: &str = "
float4 vs(uint i : SV_VertexID) : SV_Position {
    return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1);
}
float4 ps(float4 at : SV_Position) : SV_Target {
    float v = at.x;
    for (int i = 0; i < 400; i++) v = sin(v * 1.3 + at.y) + frac(v);
    return v;
}";

/// Keeps the card busy from its own device, until dropped or for `MOST`.
pub(crate) struct Busy(Arc<AtomicBool>, Option<JoinHandle<()>>);

/// Never longer than this, whatever becomes of the test.
const MOST: Duration = Duration::from_secs(4);

impl Busy {
    /// With pieces of work of about `each`, one after another.
    pub(crate) fn with(each: Duration) -> Self {
        let on = Arc::new(AtomicBool::new(true));
        let still = Arc::clone(&on);
        Self(on, Some(std::thread::spawn(move || work(&still, each))))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
        _ = self.1.take().map(JoinHandle::join);
    }
}

fn work(on: &AtomicBool, each: Duration) {
    const SIDE: u32 = 512;
    let gpu = Gpu::alone(None).unwrap();
    let (device, context) = (gpu.device(), gpu.context_alone());
    let desc = D3D11_TEXTURE2D_DESC {
        Width: SIDE,
        Height: SIDE,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    // SAFETY: Plain resources of this thread's own device, which nobody else draws with.
    let done = unsafe {
        let vs = compile_source(HLSL, s!("busy.hlsl"), s!("vs"), s!("vs_5_0")).unwrap();
        let ps = compile_source(HLSL, s!("busy.hlsl"), s!("ps"), s!("ps_5_0")).unwrap();
        let (mut v, mut p, mut texture, mut view) = (None, None, None, None);
        device.CreateVertexShader(blob_bytes(&vs), None, Some(&mut v)).unwrap();
        device.CreatePixelShader(blob_bytes(&ps), None, Some(&mut p)).unwrap();
        device.CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
        device.CreateRenderTargetView(&texture.unwrap(), None, Some(&mut view)).unwrap();
        context.VSSetShader(&v.unwrap(), None);
        context.PSSetShader(&p.unwrap(), None);
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.OMSetRenderTargets(Some(&[view]), None);
        let whole =
            D3D11_VIEWPORT { Width: SIDE as f32, Height: SIDE as f32, MaxDepth: 1.0, ..Default::default() };
        context.RSSetViewports(Some(&[whole]));
        let desc = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        let mut done = None;
        device.CreateQuery(&desc, Some(&mut done)).unwrap();
        done.unwrap()
    };
    let took = |draws: u32| draw(context, &done, draws);
    took(1);
    // How many draws take about as long as one piece is to.
    let mut draws = 8;
    while took(draws) < each / 8 && draws < 4096 {
        draws *= 2;
    }
    let draws = (f64::from(draws) * each.as_secs_f64() / took(draws).as_secs_f64()) as u32;
    let since = Instant::now();
    let (mut pieces, mut all) = (0, Duration::ZERO);
    while on.load(Ordering::Acquire) && since.elapsed() < MOST {
        all += took(draws);
        pieces += 1;
    }
    eprintln!("the card was busy with {pieces} pieces of {:?}", all / pieces.max(1));
}

/// Has the card draw so many times, and waits until it has.
fn draw(
    context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    done: &ID3D11Query,
    draws: u32,
) -> Duration {
    let since = Instant::now();
    // SAFETY: As in `work`; the event query writes one BOOL.
    unsafe {
        for _ in 0..draws.max(1) {
            context.Draw(3, 0);
        }
        context.End(done);
        context.Flush();
        let mut there = 0i32;
        while there == 0 {
            _ = context.GetData(done, Some((&raw mut there).cast()), 4, 0);
            if there == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    since.elapsed()
}
