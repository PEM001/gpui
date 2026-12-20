use std::{cell::RefCell, rc::Rc, sync::Arc};

use anyhow::Result;
use gpui::{DevicePixels, GpuSpecs, PlatformAtlas, Scene, Size, WindowBackgroundAppearance};
use windows::Win32::Foundation::HWND;

pub(crate) const WINDOWING_REQUIRES_D3D11: &str = "Windows windowing requires the `d3d11` or `opengl` feature";

#[derive(Clone)]
pub(crate) enum GraphicsSession {
    #[cfg(feature = "d3d11")]
    D3D11(gpui_renderer_d3d11::D3D11Session),
    #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
    OpenGL(gpui_renderer_wgpu::GpuContext),
}

impl GraphicsSession {
    pub(crate) fn new(disable_direct_composition: bool) -> Result<Self> {
        #[cfg(feature = "d3d11")]
        {
            return Ok(Self::D3D11(gpui_renderer_d3d11::D3D11Session::new(
                disable_direct_composition,
            )?));
        }
        #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
        {
            let _ = disable_direct_composition;
            return Ok(Self::OpenGL(Rc::new(RefCell::new(None))));
        }
        #[cfg(not(any(feature = "d3d11", feature = "opengl")))]
        {
            let _ = disable_direct_composition;
            anyhow::bail!(WINDOWING_REQUIRES_D3D11)
        }
    }

    pub(crate) fn device_monitor(
        &self,
        on_recovered: impl Fn(&Self) + Send + 'static,
    ) -> impl FnMut() -> Result<()> + Send + 'static {
        #[cfg(feature = "d3d11")]
        if let Self::D3D11(session) = self {
            let callback_session = self.clone();
            return session.device_monitor(move |_| on_recovered(&callback_session));
        }
        #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
        {
            let _ = on_recovered;
            return || Ok(());
        }
        #[cfg(not(any(feature = "d3d11", feature = "opengl")))]
        {
            let _ = on_recovered;
            match *self {}
        }
    }

    pub(crate) fn uses_direct_composition(&self) -> bool {
        #[cfg(feature = "d3d11")]
        if let Self::D3D11(session) = self {
            return session.uses_direct_composition();
        }
        false
    }
}

#[derive(Clone)]
pub(crate) enum WindowGraphics {
    #[cfg(feature = "d3d11")]
    D3D11(GraphicsSession),
    #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
    OpenGL(GraphicsSession),
    #[cfg(test)]
    Unrendered,
}

impl WindowGraphics {
    pub(crate) fn uses_direct_composition(&self) -> bool {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(session) => session.uses_direct_composition(),
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL(session) => session.uses_direct_composition(),
            #[cfg(test)]
            Self::Unrendered => false,
        }
    }

    pub(crate) fn create_renderer(&self, hwnd: HWND) -> Result<GraphicsRenderer> {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(GraphicsSession::D3D11(session)) => {
                let params = crate::direct_write::system_font_rendering_params();
                Ok(GraphicsRenderer::D3D11(session.create_renderer(hwnd, params.into())?))
            }
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL(GraphicsSession::OpenGL(context)) => {
                let window = crate::wrapper::SafeHwnd::from(hwnd);
                let config = gpui_renderer_wgpu::WgpuSurfaceConfig {
                    size: Size { width: DevicePixels(1), height: DevicePixels(1) },
                    transparent: false,
                    preferred_present_mode: None,
                };
                let renderer = gpui_renderer_wgpu::WgpuRenderer::new_gl(
                    Rc::clone(context),
                    &window,
                    config,
                )?;
                Ok(GraphicsRenderer::OpenGL { renderer, window })
            }
            #[cfg(test)]
            Self::Unrendered => Ok(GraphicsRenderer::Unrendered),
            #[allow(unreachable_patterns)]
            _ => anyhow::bail!("Graphics session does not match the enabled Windows renderer"),
        }
    }
}

pub(crate) enum GraphicsRenderer {
    #[cfg(feature = "d3d11")]
    D3D11(gpui_renderer_d3d11::D3D11Renderer),
    #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
    OpenGL {
        renderer: gpui_renderer_wgpu::WgpuRenderer,
        window: crate::wrapper::SafeHwnd,
    },
    #[cfg(test)]
    Unrendered,
}

impl GraphicsRenderer {
    pub(crate) fn recover(&mut self, session: &GraphicsSession) -> Option<Result<()>> {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(renderer) => match session {
                GraphicsSession::D3D11(session) => Some(session.recover_renderer(renderer)),
            },
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL { renderer, window } => {
                match session {
                    GraphicsSession::OpenGL(_) => Some(renderer.recover(window)),
                }
            }
            #[cfg(test)]
            Self::Unrendered => None,
        }
    }

    pub(crate) fn mark_drawable(&mut self) {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(renderer) => renderer.mark_drawable(),
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL { .. } => {}
            #[cfg(test)]
            Self::Unrendered => {}
        }
    }

    pub(crate) fn resize(&mut self, size: Size<DevicePixels>) {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(renderer) => renderer.resize(size),
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL { renderer, .. } => renderer.update_drawable_size(size),
            #[cfg(test)]
            Self::Unrendered => {}
        }
    }

    pub(crate) fn draw(&mut self, scene: &Scene, _background: WindowBackgroundAppearance) -> Result<()> {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(renderer) => renderer.draw(scene, _background),
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL { renderer, window } => {
                if renderer.device_lost() {
                    log::warn!("OpenGL GPU device was lost; attempting renderer recovery");
                    renderer.recover(window)?;
                }
                let _presented = renderer.draw(scene);
                Ok(())
            }
            #[cfg(test)]
            Self::Unrendered => Ok(()),
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn render_to_image(
        &mut self,
        scene: &Scene,
        background: WindowBackgroundAppearance,
    ) -> Result<gpui::BgraImage> {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(renderer) => renderer.render_to_image(scene, background),
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL { .. } => anyhow::bail!("OpenGL window renderer does not support render_to_image"),
            #[cfg(test)]
            Self::Unrendered => anyhow::bail!("Cannot capture an unrendered test window"),
        }
    }

    pub(crate) fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(renderer) => renderer.sprite_atlas(),
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL { renderer, .. } => renderer.sprite_atlas().clone(),
            #[cfg(test)]
            Self::Unrendered => Arc::new(gpui::HeadlessAtlas::default()),
        }
    }

    pub(crate) fn gpu_specs(&self) -> Option<GpuSpecs> {
        match self {
            #[cfg(feature = "d3d11")]
            Self::D3D11(renderer) => gpui_util::ResultExt::log_err(renderer.gpu_specs()),
            #[cfg(all(feature = "opengl", not(feature = "d3d11")))]
            Self::OpenGL { renderer, .. } => renderer.gpu_specs(),
            #[cfg(test)]
            Self::Unrendered => None,
        }
    }
}
