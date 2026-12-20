# Fractal Forge

![Fractal Forge](assets/thumbnail.png)

A studio for flying inside 3D fractals, lighting them, rendering them and exporting them as meshes.
Written in Rust with wgpu and egui.

Current version: **0.6.1**

## What it does

- **Fractals:** Mandelbulb, Kleinian, Apollonian, quaternion Julia, Sierpinski, Menger, Mandelbox, hybrid chains,
  Julia relief and lattice shell, with presets and complete "looks".
- **Navigation:** fly, orbit, zoom to the surface ahead, and "go inside" to find a room.
- **Look:** colour gradients, materials (including glass, matcap and subsurface), surface textures, grunge,
  fog, lights, bloom and grade. Looks can be saved as your own styles.
- **Rendering:** stills and keyframed sequences to PNG, EXR or HDR10, on the GPU or on the CPU.
- **Export:** OBJ, GLB or PLY meshes with UVs and baked PBR maps.

## Requirements

- Windows 10 or 11, 64-bit
- A graphics card with DirectX 12 or Vulkan (a dedicated card is strongly recommended)
- ffmpeg on PATH, only for HDR10 video encoding

The first launch prepares the graphics code and can take up to about five minutes. Later launches take seconds.

## Controls

| Input | Action |
| --- | --- |
| Right mouse | look |
| W A S D | move |
| Q / E | down / up |
| Z / C | roll |
| Shift / Ctrl | fast / slow |
| Wheel | speed |
| Click | focus |
| F | orbit the focus point |
| G | go inside |
| Ctrl+S / Ctrl+O | save / open a scene |

## CPU path tracer

Tick **CPU (path tracer)** under *Render image / sequence*. It has bounced light, soft shadows, reflections,
ray traced glass, subsurface scattering, importance-sampled sky and adaptive sampling, in double precision,
following *Physically Based Rendering* (4th edition).

- **Noise limit:** 0.05 quick test, 0.02 good, 0.01 very clean.
- **Fill light:** soft light for sealed rooms no sky can reach. 0 is strictly physical.

It is much slower than the GPU, especially on Kleinians.

`build.rs` translates the fractal and material code in `src/shaders/fractal.wgsl` into Rust, so the CPU and GPU
renderers always draw the same shapes. A shader function the CPU renderer needs to call must be listed in `ROOTS`.

## Building

```
cargo build --release
cargo test
```

Installer for other people (needs [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```
powershell -ExecutionPolicy Bypass -File installer\build_share.ps1
```

This builds the C runtime into the program and keeps local folder paths out of it.
The result is `installer\Output\FractalForgeSetup-<version>.exe`. It is not code-signed, so Windows shows a
warning on first run.

## Command line

```
fractal_forge --shot <preset number|all> <folder> <width> <height> <samples>
```

Set `FF_CPU=noise,bounces,threads` to use the CPU renderer, or `FF_SCENE=<file.json>` to render a saved scene.

## Layout

| Path | Contents |
| --- | --- |
| `src/app.rs` | the window and its panels |
| `src/scene.rs` | scene settings, presets and looks |
| `src/shaders/fractal.wgsl` | fractals, materials, GPU renderers |
| `src/cpu/` | CPU path tracer |
| `src/mesh.rs`, `src/uv.rs` | mesh export |
| `assets/` | icon, thumbnail, installer read-me |
| `installer/` | Inno Setup script and sharing build |
