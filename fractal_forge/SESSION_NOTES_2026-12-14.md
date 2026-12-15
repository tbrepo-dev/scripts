# Fractal Forge: session notes (2026-12-14)

The goal was renders that match the quality of the reference images in `C:\Users\timot\Desktop\fractals`.
The project is `C:\projects\fractal_forge` (Rust + wgpu + egui, ray-marched distance estimators).
The shader is `src/shaders/fractal.wgsl`. Settings live in `src/scene.rs`, the uniform packing in `src/gpu.rs`, the GUI in `src/app.rs`, and the headless CLI in `src/main.rs`.

---

## What was built, in order

### 1. Hybrid formula builder
- New fractal **"Hybrid Chain"** (id 7): a chain of up to 8 stages.
  - Available stages: box fold, sphere fold, abs fold, tetra fold, Menger fold, sphere inversion, bulb power, translate, twist, kaleidoscope, repeat, plane fold, scale. Each stage has an optional rotation after it.
- **Stage editor GUI**:
  - Per stage: on/off, kind, arguments, and buttons to move up/down, duplicate or delete.
  - A seed box with **random** and **next** buttons. Random draws from 5 families: box, kleinian, kifs, bulb, spiral.

### 2. Weathered stone look
- Style **"Weathered stone (rust + bone)"** and preset **"Kleinian – Weathered Cave"**.
- **Cavity tint**: AO uses a separate exponent per colour channel, so crevices go warm instead of grey.
  - There is also an optional multi-bounce AO. It is off, because the user prefers darker cavities.
- **Haze fix**: missed rays used to show raw, un-hazed sky (yellow blobs).
  - Fog now also hazes the sky, using a blurred sky sample.
  - The user chose option **D: sky blur 9**.

### 3. Styles system
- A **style** dropdown (built-in and user styles) with **save as style / update style**.
- User styles are saved to `Documents\FractalForge\styles.json`.
- A style covers material, fresnel, grunge, texture, shading, colour, tone and post.
  It does **not** cover geometry, the vortex layout or the core glow.

### 4. Subsurface scattering (SSS)
- Real SSS controls in the Material section: amount, colour, depth, softness.
  - Thickness is measured by probing inward.
  - Light passes through thin parts.
  - Shadow edges bleed into the material.
- The old effect was renamed **"back-light glow (cheap)"**.
- Question answered: translucency means light scattering *through* the material (SSS). Transmission means light passing straight through, like glass.

### 5. Julia relief and the Coral bloom style
- New fractal **"Julia Relief (2D)"** (id 8): a 2D Julia/Mandelbrot set extruded into pillows, mounds and a funnel.
- Style **"Coral bloom (soft subsurface)"**.
- ❌ **The user rejected the Julia relief / funnel layouts ("they look bad")**. The code stays, but don't pursue that direction.

### 6. Gradient editor
- **Hand-made gradient** in the Colour section, replacing the cosine palette:
  - up to 8 stops
  - repeat / mirror / clamp
  - presets (Coral reference, Weathered rust, Sapphire, Copper & teal, Bone & ink, Crimson & jade)
  - "from cosine palette"
  - **"from image…"**: k-means colour extraction; supports png/jpg/webp/bmp.

### 7. Spiral vortex layout (from the blue vortex tunnel reference)
- The **Spiral vortex** checkbox wraps any fractal into a log-polar spiral around the Z axis. Copies shrink toward the centre (Droste effect).
- Controls:
  - cells per turn, spiral arms, cell size
  - **shape inside the cell** (offset and rotation)
  - **fuse neighbours**: blends each cell with its 4 neighbours so pieces join into continuous coils. It also removes seams at cell borders.
  - **curl**: twists the pieces along the spiral.
  - **core glow**, with colour and reach: a warm emissive eye. A point light at the core barely registered, so the glow does that job instead.
- Fixed while building it:
  - the camera exactly on the axis showed nothing
  - a bright streak along the axis, solved with a cone bound

### 8. The user's Blender / Houdini seahorse Kleinian
- Source: `C:\Users\timot\Downloads\seahorse_fractal_v03.blend` (geometry nodes) and the user's VEX code.
- Ported as Kleinian variant **"Inverted (coral)"**: Jos Leys' Kleinian seen through a sphere inversion, with Knighty's distance-estimate correction.
  - Values: a = 1.89, b = 0.1, Z period 0.68, separation curve 0.45, X period 0.8089, inversion centre (0,1,1), R² = 0.64.
  - **Key detail from the VEX:** stop iterating once the orbit cycles. Without that, every distance collapses toward 0 and nothing renders.
- Presets:
  - **"Kleinian – Seahorse coral (Blender)"**: the single object.
  - **"Kleinian – Seahorse vortex"**: the coral coiled into a vortex, with the new **"Sapphire vortex"** style.
    Settings: cell size 1.8, fuse 0.3, curl 0.35, core glow 2, amber, reach 0.25.

### 9. Render quality: "crumpled paper" and artifacts
The user's complaint: forms are hard to read, the surface looks like crumpled paper, and there are dark blotches.

**Dark blotches = ambient occlusion.**
- Kleinian distance estimates read only 20–40% of the true distance once you're more than about 0.05 from the surface. So AO with a large radius (0.12) saw walls that weren't there.
- Fixes:
  - AO now self-calibrates against a tiny step near the surface.
  - Coral bloom uses an AO radius of 0.03.

**Crumpled look = surface direction measured per pixel over detail smaller than a pixel.**
- ❌ First attempt: "form smoothing" in scene units (0.03). The user found it **too soft: everything got blurred**.
- ✅ Replaced by **"de-crumple (px)"** in the Shading section, measured in **pixels**:
  - 1 = off, 2–3 = subtle.
  - Lighting ignores only wrinkles smaller than that many pixels, so the visible small forms stay.
  - Each sample uses a randomly rotated and resized stencil, so the sample accumulation averages it.
  - Coral bloom uses 2.5.
- **Main finding:** at a full 1920×1080 render with 64 samples, the crumple mostly disappears even with de-crumple off. The viewport (about 650 px wide, few samples) exaggerates it.
  **Judge the look in the viewport and get final quality from Render Still.** Render at 1080p or larger with 64+ samples, or at 2× size and scale it down.

**Also added:** the colour mapping **"Form exposure (smooth)"**, with a "detail in colour" slider. It colours ridges and sunken areas as calm zones. It works, but the user's original orbit colouring read better, so it's an option rather than the default.

### What the user likes / dislikes
- ✅ Likes:
  - the Weathered Cave with darker cavities and sky-blurred haze
  - the vortex direction
  - the feel of their own Maskit + Coral bloom render (soft, subsurface)
  - the readable forms in the AI reference (big shapes first, detail on the edges, colour separating the forms)
- ❌ Dislikes:
  - the Julia relief layouts
  - over-smoothed or blurred renders
  - noisy, crumpled surfaces
  - flat cream fog

---

## Headless test CLI (for checking without the GUI)
```
fractal_forge.exe --shot <preset#> <outdir> <w> <h> <spp>
fractal_forge.exe --de <preset#> "x,y,z;x,y,z"      (honours FF_P)
```
Env overrides added this session:

| Variable | Values |
|---|---|
| `FF_HYB` | seed |
| `FF_PAL` | palette |
| `FF_COL` | mode,scale,offset[,trap_mix] |
| `FF_TONE` | exposure,contrast,saturation |
| `FF_DOF` | aperture,focus |
| `FF_STYLE` | style index |
| `FF_AOT` | cavity tint r,g,b |
| `FF_AO` | strength,radius |
| `FF_FOGBLUR` | sky blur |
| `FF_SSS` | amount,depth,soft[,r,g,b] |
| `FF_SUN` | az,el |
| `FF_GRAD` | off / preset index / image path |
| `FF_VORTEX` | cells,arms,size[,ox,oy,oz[,rx,ry,rz]] |
| `FF_VXB` | fuse,curl |
| `FF_FORM` | de-crumple px[,colour detail] |

Note: `FF_MAT` resets the material, so don't combine it with `FF_SSS` or `FF_PAL`.

Test renders are under `shots\`: `wc\` (cave), `sss\`, `jr\`, `coral\`, `ref2\`, `vx\` (vortex), `sh\` (seahorse), `mk\` (Maskit quality tests: `final.png`, `px.png`).

## Possible next steps
- Beaded, smooth tentacles for the vortex, closer to the blue tunnel reference. That needs a different base shape, not a different layout.
- Better composition of busy views: one subject, empty space around it, background falling into haze or depth of field.
- Optionally let styles carry vortex core-glow settings.
- Optional supersampling in Render Still (render at 2× and scale down automatically).

---

## Update: the real cause of "crumpled paper" and pieces popping in and out
- **Cause:** the ray-march hit threshold, "detail (pixel eps)" in Ray march quality, defaulted to 0.5 pixel. The viewport makes that worse, because it renders at 0.6× preview resolution.
  - Dust-like fractals such as Kleinians have no true solid surface, so a loose threshold draws a lumpy shell around the real shape.
  - That shell changes with camera distance and resolution, which made pieces appear and vanish as the camera moved, gave see-through rims, and ate small distant spheres.
- **Proof:** the same camera at threshold 2 px vs 1/5 px. The 2 px render is a crumpled smear; the 1/5 px render is crisp spirals and spheres. See `shots\mk\detail.png`.
- **Fix:** the defaults are now **detail 0.12** and **max steps 600**. Scenes saved earlier keep the old values, so lower "detail" to about 0.1–0.15 by hand.
- **Ruled out:** step multiplier (changed 0.2% of pixels) and more steps.
  The cycle-break rule is required; removing it blanks the Maskit.
- **Still open:** patchy colours and diagonal seams on the big Maskit balls.
  The colour comes from the orbit trap, which jumps where the fold branches change.

---

## Update: tidier panels and an easier-to-find Save
- **Panels start collapsed:** every section is collapsed at launch except **Fractal** on the left and **Scene file** on the right.
- **Scene file moved to the top of the right panel.** It used to sit at the bottom, under Render and Export.
  - Buttons: **[ SAVE ]**, **Save as...**, **Open...**
  - Shortcuts: Ctrl+S, Ctrl+Shift+S, Ctrl+O.
  - A scene is saved as `.json` and holds everything: fractal, colour, material, lighting, post, camera, vortex, animation keys and capture box.
