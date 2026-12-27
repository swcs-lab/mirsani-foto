    #[test]
    #[ignore = "requires an interactive desktop window station and a D3D11 GPU"]
    fn hidden_window_gpu_smoke() {
        use crate::model::{ImageBuffer, ImageDraw, OverlayLayer, ViewTransform};
        use std::time::Duration;

        fn drain_present(renderer: &mut Renderer) -> RenderOutcome {
            for _ in 0..2000 {
                match renderer.poll_present().expect("poll_present") {
                    RenderOutcome::Presented => return RenderOutcome::Presented,
                    RenderOutcome::Pending => std::thread::sleep(Duration::from_millis(1)),
                }
            }
            panic!("GPU present remained Pending for 2 seconds");
        }

        fn render_and_settle(renderer: &mut Renderer, frame: &Frame<'_>) -> RenderOutcome {
            let mut outcome = renderer.render(frame).expect("render");
            for _ in 0..32 {
                if outcome == RenderOutcome::Presented
                    && !renderer.debug_last_render_used_placeholder()
                {
                    return RenderOutcome::Presented;
                }
                // Drain pending layered readbacks and asynchronous tile uploads.
                let _ = drain_present(renderer);
                if renderer.debug_last_render_used_placeholder() {
                    // Placeholder tiles were shown; render again now that the
                    // upload worker's results are published in the cache.
                    outcome = renderer.render(frame).expect("render after uploads");
                } else {
                    return RenderOutcome::Presented;
                }
            }
            panic!("GPU frame did not settle after tile uploads");
        }

        fn make_frame<'a>(
            width: u32,
            height: u32,
            background: [u8; 4],
            previous: &'a ImageBuffer,
            current: &'a ImageBuffer,
            overlay: &'a OverlayLayer,
            transform: ViewTransform,
            opacity: f32,
        ) -> Frame<'a> {
            Frame {
                width,
                height,
                background,
                image: Some(ImageDraw {
                    image: current,
                    transform,
                    opacity,
                }),
                previous: Some(ImageDraw {
                    image: previous,
                    transform,
                    opacity: 1.0,
                }),
                overlays: std::slice::from_ref(overlay),
                dirty: None,
            }
        }

        fn solid_frame<'a>(
            image: &'a ImageBuffer,
            background: [u8; 4],
            dirty: Option<(i32, i32, u32, u32)>,
        ) -> Frame<'a> {
            Frame {
                width: 64,
                height: 48,
                background,
                image: Some(ImageDraw {
                    image,
                    transform: ViewTransform {
                        scale: 40.0,
                        pan: [0.0, 0.0],
                        rotation: 0,
                    },
                    opacity: 1.0,
                }),
                previous: None,
                overlays: &[],
                dirty,
            }
        }

        unsafe {
            let hwnd = hidden_window(w!("MirsaniFotoRenderSmokeClass"));
            let original_exstyle = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            // Layered-fallback phase first so we can verify dirty scissored
            // composition and DIB pixels through the layered presenter.
            Renderer::debug_set_dcomp_disabled(true);
            Renderer::debug_set_hold_uploads(false);

            let previous = ImageBuffer::filled(2, 2, [255, 0, 0, 255]);
            let current = ImageBuffer::filled(2, 2, [0, 0, 255, 255]);
            let overlay = OverlayLayer::new(4, 4, 2, 2, vec![0, 0, 255, 128].repeat(4));
            let transform = ViewTransform {
                scale: 4.0,
                pan: [3.0, -2.0],
                rotation: 1,
            };

            let mut renderer = Renderer::new_cpu(hwnd, 64, 48).expect("cpu init");
            assert_eq!(renderer.backend_name(), "CPU");

            renderer
                .try_switch_to_gpu(hwnd, 64, 48)
                .expect("GPU initialization failed on this machine");
            assert!(renderer.is_gpu());
            assert_eq!(renderer.backend_name(), "GPU (D3D11)");

            let frame = make_frame(
                64, 48, [0, 0, 0, 0], &previous, &current, &overlay, transform, 0.6,
            );
            assert_eq!(
                render_and_settle(&mut renderer, &frame),
                RenderOutcome::Presented
            );

            let mut frame = make_frame(
                64, 48, [20, 40, 60, 255], &previous, &current, &overlay, transform, 1.0,
            );
            assert_eq!(
                render_and_settle(&mut renderer, &frame),
                RenderOutcome::Presented
            );

            // Dirty full-surface update after the initial full composition.
            frame.dirty = Some((4, 4, 16, 12));
            assert_eq!(
                render_and_settle(&mut renderer, &frame),
                RenderOutcome::Presented
            );

            let mut dirty_alpha = make_frame(
                64, 48, [255, 0, 0, 255], &previous, &current, &overlay, transform, 0.4,
            );
            dirty_alpha.dirty = Some((0, 0, 8, 8));
            assert_eq!(
                render_and_settle(&mut renderer, &dirty_alpha),
                RenderOutcome::Presented
            );

            // Burst of dirty frames queued without polling: exercises the async
            // staging ring, FIFO ordering, and the deferred-copy fallback.
            for i in 0..6i32 {
                let mut burst = make_frame(
                    64,
                    48,
                    [(i * 30) as u8, 80, 120, 255],
                    &previous,
                    &current,
                    &overlay,
                    transform,
                    0.7,
                );
                burst.dirty = Some(((i % 4) * 8, (i / 4) * 8, 12, 8));
                let _ = renderer.render(&burst).expect("burst render");
            }
            assert_eq!(drain_present(&mut renderer), RenderOutcome::Presented);
            assert_eq!(
                renderer.poll_present().expect("idle poll"),
                RenderOutcome::Presented
            );

            // Deterministic multi-pass dirty verification through the presented
            // DIB: full blue frame, then scissored red draws on disjoint dirty
            // rects, then a larger dirty copy that reveals offscreen pixels
            // outside those earlier rects (catches scissor-clear/draw bugs).
            let blue = ImageBuffer::filled(2, 2, [255, 0, 0, 255]);
            let red = ImageBuffer::filled(2, 2, [0, 0, 255, 255]);
            assert_eq!(
                render_and_settle(&mut renderer, &solid_frame(&blue, [0, 0, 0, 0], None)),
                RenderOutcome::Presented
            );
            let snapshot = renderer
                .debug_presenter_snapshot()
                .expect("gpu DIB snapshot after full frame");
            let px = |snapshot: &[u8], x: u32, y: u32| -> [u8; 4] {
                let i = ((y * 64 + x) * 4) as usize;
                [
                    snapshot[i],
                    snapshot[i + 1],
                    snapshot[i + 2],
                    snapshot[i + 3],
                ]
            };
            assert_eq!(snapshot.len(), 64 * 48 * 4);
            assert!(snapshot.chunks_exact(4).all(|p| p == [255, 0, 0, 255]));

            // Dirty A: red inside (16,16,16,16) only.
            assert_eq!(
                render_and_settle(
                    &mut renderer,
                    &solid_frame(&red, [0, 0, 0, 0], Some((16, 16, 16, 16)))
                ),
                RenderOutcome::Presented
            );
            let snapshot = renderer.debug_presenter_snapshot().expect("DIB A");
            assert_eq!(px(&snapshot, 16, 16), [0, 0, 255, 255]);
            assert_eq!(px(&snapshot, 31, 31), [0, 0, 255, 255]);
            assert_eq!(px(&snapshot, 15, 16), [255, 0, 0, 255]);
            assert_eq!(px(&snapshot, 32, 16), [255, 0, 0, 255]);
            assert_eq!(px(&snapshot, 16, 32), [255, 0, 0, 255]);
            // Scissored clear/draw must leave the offscreen pixels outside A intact.
            let off = renderer
                .debug_offscreen_pixels()
                .expect("offscreen A readback")
                .expect("gpu offscreen");
            assert_eq!(px(&off, 16, 16), [0, 0, 255, 255]);
            assert_eq!(px(&off, 31, 31), [0, 0, 255, 255]);
            assert_eq!(px(&off, 15, 16), [255, 0, 0, 255]);
            assert_eq!(px(&off, 32, 16), [255, 0, 0, 255]);
            assert_eq!(px(&off, 10, 10), [255, 0, 0, 255]);
            assert_eq!(px(&off, 0, 0), [255, 0, 0, 255]);

            // Dirty B: red inside (0,0,8,8) only.
            assert_eq!(
                render_and_settle(
                    &mut renderer,
                    &solid_frame(&red, [0, 0, 0, 0], Some((0, 0, 8, 8)))
                ),
                RenderOutcome::Presented
            );
            let snapshot = renderer.debug_presenter_snapshot().expect("DIB B");
            assert_eq!(px(&snapshot, 0, 0), [0, 0, 255, 255]);
            assert_eq!(px(&snapshot, 7, 7), [0, 0, 255, 255]);
            assert_eq!(px(&snapshot, 8, 0), [255, 0, 0, 255]);
            assert_eq!(px(&snapshot, 20, 20), [0, 0, 255, 255]);
            let off = renderer
                .debug_offscreen_pixels()
                .expect("offscreen B readback")
                .expect("gpu offscreen");
            assert_eq!(px(&off, 0, 0), [0, 0, 255, 255]);
            assert_eq!(px(&off, 8, 0), [255, 0, 0, 255]);
            assert_eq!(px(&off, 10, 10), [255, 0, 0, 255]);
            assert_eq!(px(&off, 20, 20), [0, 0, 255, 255]);

            // Dirty C: larger (0,0,32,32) red update. Its whole dirty rect is
            // recomposed red and copied, while everything outside C keeps the
            // original blue frame from the DIB.
            assert_eq!(
                render_and_settle(
                    &mut renderer,
                    &solid_frame(&red, [0, 0, 0, 0], Some((0, 0, 32, 32)))
                ),
                RenderOutcome::Presented
            );
            let snapshot = renderer.debug_presenter_snapshot().expect("DIB C");
            for y in 0..48u32 {
                for x in 0..64u32 {
                    let expected = if x < 32 && y < 32 {
                        [0, 0, 255, 255]
                    } else {
                        [255, 0, 0, 255]
                    };
                    assert_eq!(
                        px(&snapshot, x, y),
                        expected,
                        "unexpected dirty-C pixel at ({x},{y})"
                    );
                }
            }
            let off = renderer
                .debug_offscreen_pixels()
                .expect("offscreen C readback")
                .expect("gpu offscreen");
            for y in 0..48u32 {
                for x in 0..64u32 {
                    let expected = if x < 32 && y < 32 {
                        [0, 0, 255, 255]
                    } else {
                        [255, 0, 0, 255]
                    };
                    assert_eq!(
                        px(&off, x, y),
                        expected,
                        "unexpected dirty-C offscreen pixel at ({x},{y})"
                    );
                }
            }

            renderer.resize(80, 60).expect("gpu resize");
            let mut resized = make_frame(
                80, 60, [0, 0, 0, 0], &previous, &current, &overlay, transform, 0.5,
            );
            // A dirty rect immediately after resize must still force a full present.
            resized.dirty = Some((1, 1, 10, 10));
            assert_eq!(
                render_and_settle(&mut renderer, &resized),
                RenderOutcome::Presented
            );

            renderer.resize(0, 0).expect("gpu zero resize");
            let zero = Frame {
                width: 0,
                height: 0,
                background: [0, 0, 0, 0],
                image: None,
                previous: None,
                overlays: &[],
                dirty: None,
            };
            assert_eq!(
                renderer.render(&zero).expect("gpu zero render"),
                RenderOutcome::Presented
            );

            renderer.resize(64, 48).expect("gpu restore resize");
            let frame = make_frame(
                64, 48, [20, 40, 60, 255], &previous, &current, &overlay, transform, 1.0,
            );
            assert_eq!(
                render_and_settle(&mut renderer, &frame),
                RenderOutcome::Presented
            );

            // Power-of-two alternating red/blue pattern, minified 9x: with
            // mipmaps + trilinear sampling every mip level >= 1 averages the
            // columns to purple, whereas base-mip bilinear would sample exact
            // saturated red texels at these pixel positions.
            let mip_dim = 256u32;
            let mut mip_data = vec![0u8; (mip_dim * mip_dim * 4) as usize];
            for y in 0..mip_dim {
                for x in 0..mip_dim {
                    let px = if x % 2 == 0 {
                        [0, 0, 255, 255]
                    } else {
                        [255, 0, 0, 255]
                    };
                    let i = ((y * mip_dim + x) * 4) as usize;
                    mip_data[i..i + 4].copy_from_slice(&px);
                }
            }
            let mip_image = ImageBuffer::new(mip_dim, mip_dim, mip_data);
            let mip_frame = Frame {
                width: 64,
                height: 48,
                background: [0, 0, 0, 0],
                image: Some(ImageDraw {
                    image: &mip_image,
                    transform: ViewTransform {
                        scale: 1.0 / 9.0,
                        pan: [0.0, 0.0],
                        rotation: 0,
                    },
                    opacity: 1.0,
                }),
                previous: None,
                overlays: &[],
                dirty: None,
            };
            assert_eq!(
                render_and_settle(&mut renderer, &mip_frame),
                RenderOutcome::Presented
            );
            let snapshot = renderer.debug_presenter_snapshot().expect("DIB mip frame");
            for x in [30u32, 32, 34, 36, 38, 40, 42] {
                let p = px(&snapshot, x, 24);
                assert!(
                    p[0] > 90 && p[2] > 90 && p[3] == 255,
                    "expected mip-averaged purple at ({x},24), got {p:?}"
                );
            }

            // Large source > 4096 wide with alternating red/blue columns:
            // exercises lazy tiled upload, mip generation/trilinear sampling,
            // and tile-boundary drawing (tile widths are non-power-of-two so
            // high-mip texels form a red/blue gradient rather than uniform
            // purple; every covered pixel must still be opaque and mixed).
            let large_w = 4200u32;
            let large_h = 400u32;
            let mut large_data = vec![0u8; (large_w * large_h * 4) as usize];
            for y in 0..large_h {
                for x in 0..large_w {
                    let px = if x % 2 == 0 {
                        [0, 0, 255, 255] // red
                    } else {
                        [255, 0, 0, 255] // blue
                    };
                    let i = ((y * large_w + x) * 4) as usize;
                    large_data[i..i + 4].copy_from_slice(&px);
                }
            }
            let large = ImageBuffer::new(large_w, large_h, large_data);
            let large_frame = Frame {
                width: 64,
                height: 48,
                background: [0, 0, 0, 0],
                image: Some(ImageDraw {
                    image: &large,
                    transform: ViewTransform {
                        scale: 64.0 / large_w as f32,
                        pan: [0.0, 0.0],
                        rotation: 0,
                    },
                    opacity: 1.0,
                }),
                previous: None,
                overlays: &[],
                dirty: None,
            };
            // Non-blocking async tile upload: hold the worker, verify the render
            // returns Pending with placeholder tiles and poll stays Pending, then
            // release and verify tiles become ready across poll calls.
            Renderer::debug_set_hold_uploads(true);
            let first = renderer
                .render(&large_frame)
                .expect("render large with held uploads");
            assert_eq!(
                first,
                RenderOutcome::Pending,
                "missing tiles must not block render"
            );
            assert!(renderer.debug_pending_upload_count() > 0);
            assert!(renderer.debug_last_render_used_placeholder());
            assert_eq!(
                renderer.poll_present().expect("poll while uploads held"),
                RenderOutcome::Pending
            );
            assert!(renderer.debug_pending_upload_count() > 0);
            Renderer::debug_set_hold_uploads(false);
            assert_eq!(drain_present(&mut renderer), RenderOutcome::Presented);
            assert_eq!(renderer.debug_pending_upload_count(), 0);

            assert_eq!(
                render_and_settle(&mut renderer, &large_frame),
                RenderOutcome::Presented
            );
            let snapshot = renderer.debug_presenter_snapshot().expect("DIB large fit");
            for x in [4u32, 12, 20, 28, 32, 36, 44, 52] {
                let p = px(&snapshot, x, 24);
                assert!(
                    p[3] == 255 && p[0] as u32 + p[2] as u32 > 150,
                    "expected opaque mixed color at ({x},24), got {p:?}"
                );
            }

            // Zoomed dirty update crossing the internal tile boundary (~x=29):
            // only the visible subset of tiles is selected and mip sampling
            // still averages the alternating columns.
            let large_dirty = Frame {
                width: 64,
                height: 48,
                background: [0, 0, 0, 0],
                image: Some(ImageDraw {
                    image: &large,
                    transform: ViewTransform {
                        scale: 0.5,
                        pan: [-1000.0, 0.0],
                        rotation: 0,
                    },
                    opacity: 1.0,
                }),
                previous: None,
                overlays: &[],
                dirty: Some((0, 0, 64, 48)),
            };
            assert_eq!(
                render_and_settle(&mut renderer, &large_dirty),
                RenderOutcome::Presented
            );
            let snapshot = renderer.debug_presenter_snapshot().expect("DIB large zoom");
            for (x, y) in [(8u32, 24u32), (24, 12), (24, 36), (29, 24), (40, 24), (56, 24)] {
                let p = px(&snapshot, x, y);
                assert!(
                    p[3] == 255 && p[0] as u32 + p[2] as u32 > 150,
                    "expected opaque mixed color at ({x},{y}), got {p:?}"
                );
            }

            renderer
                .fallback_to_cpu(hwnd, 64, 48)
                .expect("fallback to cpu");
            assert!(!renderer.is_gpu());
            assert_eq!(renderer.backend_name(), "CPU");
            assert_eq!(
                renderer.poll_present().expect("cpu poll"),
                RenderOutcome::Presented
            );
            assert_eq!(
                renderer
                    .render(&frame)
                    .expect("cpu layered render after fallback"),
                RenderOutcome::Presented
            );

            // ---- DirectComposition primary GPU path ----
            use windows::Win32::UI::WindowsAndMessaging::{
                GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOREDIRECTIONBITMAP,
            };
            Renderer::debug_set_dcomp_disabled(false);
            let layered_bit = WS_EX_LAYERED.0 as isize;
            let no_redirection_bit = WS_EX_NOREDIRECTIONBITMAP.0 as isize;

            let dcomp_prev = ImageBuffer::filled(2, 2, [255, 0, 0, 255]);
            let dcomp_cur = ImageBuffer::filled(2, 2, [0, 0, 255, 255]);
            let dcomp_overlay =
                OverlayLayer::new(4, 4, 2, 2, vec![0, 0, 255, 128].repeat(4));
            let mut dcomp_renderer =
                Renderer::new_cpu(hwnd, 64, 48).expect("cpu init for DComp");
            assert!(!dcomp_renderer.uses_direct_composition());
            dcomp_renderer
                .try_switch_to_gpu(hwnd, 64, 48)
                .expect("GPU/DirectComposition init failed");
            assert!(dcomp_renderer.is_gpu());
            assert!(
                dcomp_renderer.uses_direct_composition(),
                "expected DirectComposition primary GPU path on this host"
            );
            assert_eq!(dcomp_renderer.backend_name(), "GPU (D3D11)");
            assert!(
                dcomp_renderer.debug_gpu_sampler_is_anisotropic(),
                "sampler must use anisotropic filtering with MaxAnisotropy 8"
            );
            let (image_budget, overlay_budget) = dcomp_renderer.debug_gpu_cache_budgets();
            assert!(image_budget > 0 && image_budget <= 128 * 1024 * 1024);
            assert!(overlay_budget > 0 && overlay_budget <= 32 * 1024 * 1024);
            let exstyle = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            assert_eq!(
                exstyle & no_redirection_bit,
                no_redirection_bit,
                "DComp window must gain WS_EX_NOREDIRECTIONBITMAP"
            );
            assert_eq!(
                exstyle & layered_bit,
                0,
                "DComp window must drop WS_EX_LAYERED"
            );

            let dcomp_frame = make_frame(
                64,
                48,
                [0, 0, 0, 0],
                &dcomp_prev,
                &dcomp_cur,
                &dcomp_overlay,
                transform,
                0.6,
            );
            assert_eq!(
                render_and_settle(&mut dcomp_renderer, &dcomp_frame),
                RenderOutcome::Presented
            );
            let mut dcomp_opaque = make_frame(
                64,
                48,
                [20, 40, 60, 255],
                &dcomp_prev,
                &dcomp_cur,
                &dcomp_overlay,
                transform,
                1.0,
            );
            dcomp_opaque.dirty = Some((4, 4, 16, 12));
            assert_eq!(
                render_and_settle(&mut dcomp_renderer, &dcomp_opaque),
                RenderOutcome::Presented
            );
            // Large tiled source on the DComp path: async uploads settle across poll calls.
            assert_eq!(
                render_and_settle(&mut dcomp_renderer, &large_frame),
                RenderOutcome::Presented
            );

            dcomp_renderer.resize(80, 60).expect("DComp resize");
            let dcomp_resized = make_frame(
                80,
                60,
                [0, 0, 0, 0],
                &dcomp_prev,
                &dcomp_cur,
                &dcomp_overlay,
                transform,
                0.5,
            );
            assert_eq!(
                render_and_settle(&mut dcomp_renderer, &dcomp_resized),
                RenderOutcome::Presented
            );
            dcomp_renderer.resize(0, 0).expect("DComp zero resize");
            let zero = Frame {
                width: 0,
                height: 0,
                background: [0, 0, 0, 0],
                image: None,
                previous: None,
                overlays: &[],
                dirty: None,
            };
            assert_eq!(
                dcomp_renderer.render(&zero).expect("DComp zero render"),
                RenderOutcome::Presented
            );
            dcomp_renderer.resize(64, 48).expect("DComp restore resize");
            assert_eq!(
                render_and_settle(&mut dcomp_renderer, &dcomp_frame),
                RenderOutcome::Presented
            );

            // Device-removal fault injection at poll_present + main-style fallback.
            dcomp_renderer.debug_set_gpu_fault(2);
            let poll_err = dcomp_renderer
                .poll_present()
                .expect_err("simulated poll device removal");
            assert!(
                poll_err.starts_with("GPU device removed/reset:"),
                "expected classified device-removal error, got: {poll_err}"
            );
            dcomp_renderer
                .fallback_to_cpu(hwnd, 64, 48)
                .expect("fallback after simulated poll device removal");
            assert!(!dcomp_renderer.is_gpu());
            assert!(!dcomp_renderer.uses_direct_composition());
            let restored = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            assert_eq!(
                restored & layered_bit,
                layered_bit,
                "WS_EX_LAYERED must be restored for CPU layered fallback"
            );
            assert_eq!(
                restored, original_exstyle,
                "fallback must restore the exact original layered window style"
            );
            let cpu_fallback_frame = make_frame(
                64,
                48,
                [20, 40, 60, 255],
                &dcomp_prev,
                &dcomp_cur,
                &dcomp_overlay,
                transform,
                1.0,
            );
            assert_eq!(
                dcomp_renderer
                    .render(&cpu_fallback_frame)
                    .expect("CPU layered render after DComp fallback"),
                RenderOutcome::Presented
            );

            // Device-removal fault injection at render + fallback again.
            dcomp_renderer
                .try_switch_to_gpu(hwnd, 64, 48)
                .expect("GPU/DComp re-init after fallback");
            assert!(dcomp_renderer.uses_direct_composition());
            dcomp_renderer.debug_set_gpu_fault(1);
            let render_err = dcomp_renderer
                .render(&cpu_fallback_frame)
                .expect_err("simulated render device removal");
            assert!(
                render_err.starts_with("GPU device removed/reset:"),
                "expected classified device-removal error, got: {render_err}"
            );
            dcomp_renderer
                .fallback_to_cpu(hwnd, 64, 48)
                .expect("fallback after simulated render device removal");
            assert!(!dcomp_renderer.is_gpu());
            assert_eq!(
                dcomp_renderer
                    .render(&cpu_fallback_frame)
                    .expect("final CPU layered render"),
                RenderOutcome::Presented
            );

            // A window created without WS_EX_NOREDIRECTIONBITMAP (as would
            // happen if main only supplied WS_EX_LAYERED) must gracefully fall
            // back to the layered GPU path instead of failing GPU init.
            let layered_only_hwnd = hidden_window_with_exstyle(
                w!("MirsaniFotoRenderLayeredOnlyClass"),
                WS_EX_LAYERED,
            );
            let layered_only_exstyle = GetWindowLongPtrW(layered_only_hwnd, GWL_EXSTYLE);
            let mut layered_only_renderer =
                Renderer::new_cpu(layered_only_hwnd, 64, 48).expect("layered-only cpu init");
            layered_only_renderer
                .try_switch_to_gpu(layered_only_hwnd, 64, 48)
                .expect("layered-only GPU fallback init");
            assert!(layered_only_renderer.is_gpu());
            assert!(
                !layered_only_renderer.uses_direct_composition(),
                "WS_EX_LAYERED-only window must use layered GPU fallback"
            );
            assert_eq!(
                GetWindowLongPtrW(layered_only_hwnd, GWL_EXSTYLE),
                layered_only_exstyle,
                "failed DComp init must not corrupt layered-only window style"
            );
            let layered_only_frame = make_frame(
                64,
                48,
                [0, 0, 0, 0],
                &dcomp_prev,
                &dcomp_cur,
                &dcomp_overlay,
                transform,
                0.7,
            );
            assert_eq!(
                render_and_settle(&mut layered_only_renderer, &layered_only_frame),
                RenderOutcome::Presented
            );
            assert_eq!(
                GetWindowLongPtrW(layered_only_hwnd, GWL_EXSTYLE),
                layered_only_exstyle,
                "failed DComp style switch must leave layered style untouched"
            );
            layered_only_renderer
                .fallback_to_cpu(layered_only_hwnd, 64, 48)
                .expect("layered-only fallback to cpu");
            assert!(!layered_only_renderer.is_gpu());
            assert_eq!(
                layered_only_renderer
                    .render(&layered_only_frame)
                    .expect("layered-only cpu render"),
                RenderOutcome::Presented
            );
            let _ = DestroyWindow(layered_only_hwnd);

            Renderer::debug_set_dcomp_disabled(false);
            Renderer::debug_set_hold_uploads(false);
            let _ = DestroyWindow(hwnd);
        }
    }
