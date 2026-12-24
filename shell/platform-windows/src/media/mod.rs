//! Windows 11 native media playback infrastructure for Mako Media (`mako-media.exe`).
//!
//! - [`shader`]: HLSL compilation (`video_present.hlsl`) and YUV/P010/HDR constant-buffer math.
//! - [`video_pipeline`]: D3D11 flip-model video presenter with zero-copy D3D11VA and software upload.

pub mod shader;
pub mod video_pipeline;

pub use shader::VideoShaderParams;
pub use video_pipeline::{VideoFrameSurface, VideoPresenter};
