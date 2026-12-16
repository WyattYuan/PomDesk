use super::*;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};
use windows::Win32::Graphics::{
    Direct3D::D3D_DRIVER_TYPE_HARDWARE,
    Direct3D11::*,
    Dxgi::{Common::DXGI_SAMPLE_DESC, IDXGISurface},
};

// One device per UI thread. A canvas owns its render target, never another
// panel's pixels. Dropping the last hardware canvas releases the device.
struct Device {
    gpu: ID3D11Device,
    factory: ID2D1Factory,
}
thread_local! {
    static SOFTWARE_FACTORY: RefCell<Weak<ID2D1Factory>> = const { RefCell::new(Weak::new()) };
    static DEVICE: RefCell<Weak<Device>> = const { RefCell::new(Weak::new()) };
}

// Only the software factory is shared. Brushes, bound DCs and error
// recovery belong to an individual panel. Release the cache with the last panel.
unsafe fn software_factory() -> Result<Rc<ID2D1Factory>> {
    if let Some(factory) = SOFTWARE_FACTORY.with_borrow(Weak::upgrade) {
        return Ok(factory);
    }
    let factory = Rc::new(D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?);
    SOFTWARE_FACTORY.with_borrow_mut(|slot| *slot = Rc::downgrade(&factory));
    Ok(factory)
}

impl Device {
    unsafe fn acquire() -> Result<Rc<Self>> {
        if let Some(device) = DEVICE.with_borrow(Weak::upgrade) {
            if device.gpu.GetDeviceRemovedReason().is_ok() {
                return Ok(device);
            }
        }
        let mut gpu = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut gpu),
            None,
            None,
        )?;
        let device = Rc::new(Self {
            gpu: gpu.ok_or_else(|| Error::from(E_FAIL))?,
            factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
        });
        DEVICE.with_borrow_mut(|slot| *slot = Rc::downgrade(&device));
        Ok(device)
    }

    unsafe fn texture(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
        let mut texture = None;
        self.gpu.CreateTexture2D(desc, None, Some(&mut texture))?;
        texture.ok_or_else(|| Error::from(E_FAIL))
    }
}

enum Storage {
    Software {
        dc: ID2D1DCRenderTarget,
        _factory: Rc<ID2D1Factory>,
    },
    Hardware {
        device: Rc<Device>,
        surface: ID3D11Texture2D,
        staging: ID3D11Texture2D,
    },
}

pub(super) struct Target {
    pub surface: ID2D1RenderTarget,
    pub brush: ID2D1SolidColorBrush,
    storage: Storage,
}

impl Target {
    pub unsafe fn new(hardware: bool, width: i32, height: i32) -> Result<Self> {
        let mut properties = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: pixels(),
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        };
        let (surface, storage) = if hardware {
            let device = Device::acquire()?;
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: width as u32,
                Height: height as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let surface = device.texture(&desc)?;
            desc.BindFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let staging = device.texture(&desc)?;
            let dxgi: IDXGISurface = surface.cast()?;
            properties.r#type = D2D1_RENDER_TARGET_TYPE_HARDWARE;
            let target = device
                .factory
                .CreateDxgiSurfaceRenderTarget(&dxgi, &properties)?;
            (
                target,
                Storage::Hardware {
                    device,
                    surface,
                    staging,
                },
            )
        } else {
            let factory = software_factory()?;
            properties.r#type = D2D1_RENDER_TARGET_TYPE_SOFTWARE;
            let dc = factory.CreateDCRenderTarget(&properties)?;
            (
                dc.cast()?,
                Storage::Software {
                    dc,
                    _factory: factory,
                },
            )
        };
        surface.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let brush = surface.CreateSolidColorBrush(&color(0xffffff, 1.), None)?;
        Ok(Self {
            surface,
            brush,
            storage,
        })
    }

    pub fn hardware(&self) -> bool {
        matches!(self.storage, Storage::Hardware { .. })
    }

    pub unsafe fn begin(&self, layer: &Image) -> Result<()> {
        if let Storage::Software { dc, .. } = &self.storage {
            dc.BindDC(
                layer.dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: layer.w,
                    bottom: layer.h,
                },
            )?;
        }
        self.surface.BeginDraw();
        self.surface.Clear(Some(&color(0, 0.)));
        Ok(())
    }

    pub unsafe fn finish(&self, layer: &mut Image) -> Result<()> {
        self.surface.EndDraw(None, None)?;
        if let Storage::Hardware {
            device,
            surface,
            staging,
        } = &self.storage
        {
            // SysListView32 composites into its own DC, including WM_PRINT.
            // Read back only changed tiles, respecting the driver's row pitch.
            let context = device.gpu.GetImmediateContext()?;
            context.CopyResource(staging, surface);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let _ = GdiFlush();
            let width = layer.w as usize;
            for (y, row) in layer.pixels().chunks_exact_mut(width).enumerate() {
                let source = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                std::ptr::copy_nonoverlapping(source, row.as_mut_ptr().cast(), width * 4);
            }
            context.Unmap(staging, 0);
        }
        Ok(())
    }
}

#[test]
fn software_panels_keep_distinct_pixels_and_release_the_shared_factory() -> Result<()> {
    unsafe {
        let first = Target::new(false, 36, 40)?;
        let factory = SOFTWARE_FACTORY.with_borrow(Weak::clone);
        let mut a = Image::new(36, 40)?;
        first.begin(&a)?;
        first.surface.Clear(Some(&color(0xef7524, 1.)));

        // A second panel can draw and go away without disturbing a paint in progress.
        let second = Target::new(false, 48, 28)?;
        assert!(SOFTWARE_FACTORY.with_borrow(|current| factory.ptr_eq(current)));
        let mut b = Image::new(48, 28)?;
        second.begin(&b)?;
        second.surface.Clear(Some(&color(0x189ed2, 1.)));
        second.finish(&mut b)?;
        drop(second);
        first.finish(&mut a)?;
        assert!(a.copy().bgra.iter().all(|&p| p == 0xffef7524));
        assert!(b.copy().bgra.iter().all(|&p| p == 0xff189ed2));
        drop(first);
        assert!(factory.upgrade().is_none());
        Ok(())
    }
}
