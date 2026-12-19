//! Cross-platform GPU renderer backend stubs for macOS (`Metal`) and Windows (`DX12`).

use std::io;

use iney_math::Size;

use crate::{DisplayList, FrameStats, PixelFormat, RenderBackend, TextureId};

#[derive(Debug, Default)]
pub struct MetalRendererStub;

impl RenderBackend for MetalRendererStub {
    fn resize(&mut self, _physical_size: Size, _scale_factor: f32) {}
    fn upload_texture(
        &mut self,
        id: Option<TextureId>,
        _width: u32,
        _height: u32,
        _format: PixelFormat,
        _pixels: &[u8],
    ) -> TextureId {
        id.unwrap_or(TextureId::R8_DEFAULT)
    }
    fn render(&mut self, _list: &DisplayList) -> io::Result<FrameStats> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Metal backend is a contract stub",
        ))
    }
}

#[derive(Debug, Default)]
pub struct Dx12RendererStub;

impl RenderBackend for Dx12RendererStub {
    fn resize(&mut self, _physical_size: Size, _scale_factor: f32) {}
    fn upload_texture(
        &mut self,
        id: Option<TextureId>,
        _width: u32,
        _height: u32,
        _format: PixelFormat,
        _pixels: &[u8],
    ) -> TextureId {
        id.unwrap_or(TextureId::R8_DEFAULT)
    }
    fn render(&mut self, _list: &DisplayList) -> io::Result<FrameStats> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "DX12 backend is a contract stub",
        ))
    }
}
