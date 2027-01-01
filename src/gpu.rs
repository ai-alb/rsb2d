//! The Direct3D device and the swap chain buffer that Direct2D draws into.
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE;
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;

/// The back buffer of `swap` as something Direct2D can draw into.
pub fn bitmap(dc: &ID2D1DeviceContext, swap: &IDXGISwapChain1, scale: f32) -> Result<ID2D1Bitmap1> {
    target_of(dc, swap, scale, D2D1_ALPHA_MODE_IGNORE)
}

fn target_of(dc: &ID2D1DeviceContext, swap: &IDXGISwapChain1, scale: f32, alpha: D2D1_ALPHA_MODE) -> Result<ID2D1Bitmap1> {
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha },
        dpiX: 96.0 * scale,
        dpiY: 96.0 * scale,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        ..Default::default()
    };
    unsafe {
        let surface: IDXGISurface = swap.GetBuffer(0)?;
        dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))
    }
}

/// An opaque flip swap chain for DirectComposition.
pub fn swap_chain(device: &ID3D11Device, size: (u32, u32), buffers: u32) -> Result<IDXGISwapChain1> {
    chain(device, size, buffers, DXGI_ALPHA_MODE_IGNORE)
}

fn chain(device: &ID3D11Device, size: (u32, u32), buffers: u32, alpha: DXGI_ALPHA_MODE) -> Result<IDXGISwapChain1> {
    let dxgi: IDXGIDevice = device.cast()?;
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: size.0,
        Height: size.1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: buffers,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: alpha,
        ..Default::default()
    };
    unsafe {
        let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
        factory.CreateSwapChainForComposition(device, &desc, None::<&IDXGIOutput>)
    }
}

pub fn d3d(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(None::<&IDXGIAdapter>, driver, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)?;
    }
    device.ok_or_else(|| E_FAIL.into())
}
