    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW, WINDOW_EX_STYLE,
        WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
    };

    unsafe extern "system" fn test_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    /// Creates an off-screen popup window with explicit extended style.
    fn hidden_window_with_exstyle(class_name: PCWSTR, exstyle: WINDOW_EX_STYLE) -> HWND {
        unsafe {
            let hinstance = GetModuleHandleW(None).expect("module handle");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(test_wndproc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            // Layered windows require WS_EX_LAYERED for UpdateLayeredWindow;
            // DirectComposition additionally needs WS_EX_NOREDIRECTIONBITMAP,
            // which must be supplied at CreateWindowExW time. The window stays
            // hidden because it is never shown.
            let _ = RegisterClassW(&wc);
            CreateWindowExW(
                exstyle,
                class_name,
                w!("mirsani foto render test"),
                WS_POPUP,
                0,
                0,
                64,
                48,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW failed")
        }
    }

    fn hidden_window(class_name: PCWSTR) -> HWND {
        hidden_window_with_exstyle(
            class_name,
            WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP,
        )
    }

    #[test]
    fn cpu_renderer_handles_zero_and_tiny_sizes() {
        let hwnd = hidden_window(w!("MirsaniFotoRenderTinyClass"));
        let mut renderer = Renderer::new_cpu(hwnd, 0, 0).expect("cpu init");
        assert!(!renderer.is_gpu());
        assert_eq!(renderer.backend_name(), "CPU");

        let frame = Frame {
            width: 0,
            height: 0,
            background: [0, 0, 0, 255],
            image: None,
            previous: None,
            overlays: &[],
            dirty: None,
        };
        assert_eq!(
            renderer.render(&frame).expect("zero render"),
            RenderOutcome::Presented
        );
        assert_eq!(
            renderer.poll_present().expect("cpu poll"),
            RenderOutcome::Presented
        );

        renderer.resize(1, 1).expect("tiny resize");
        let frame = Frame {
            width: 1,
            height: 1,
            background: [0, 0, 0, 0],
            image: None,
            previous: None,
            overlays: &[],
            dirty: None,
        };
        assert_eq!(
            renderer.render(&frame).expect("tiny render"),
            RenderOutcome::Presented
        );
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn render_syncs_surface_size_from_frame() {
        let hwnd = hidden_window(w!("MirsaniFotoRenderSyncClass"));
        let mut renderer = Renderer::new_cpu(hwnd, 4, 4).expect("cpu init");
        let frame = Frame {
            width: 2,
            height: 3,
            background: [0, 0, 0, 0],
            image: None,
            previous: None,
            overlays: &[],
            dirty: None,
        };
        assert_eq!(
            renderer
                .render(&frame)
                .expect("render after implicit resize"),
            RenderOutcome::Presented
        );
        assert_eq!((renderer.width, renderer.height), (2, 3));
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn cpu_layered_dirty_updates_present() {
        use crate::model::{ImageBuffer, ImageDraw, ViewTransform};

        unsafe {
            let hwnd = hidden_window(w!("MirsaniFotoRenderDirtyClass"));
            let mut renderer = Renderer::new_cpu(hwnd, 8, 8).expect("cpu init");
            let image = ImageBuffer::filled(4, 4, [255, 0, 0, 255]);
            let transform = ViewTransform {
                scale: 1.0,
                pan: [0.0, 0.0],
                rotation: 0,
            };
            let frame = Frame {
                width: 8,
                height: 8,
                background: [0, 0, 0, 0],
                image: Some(ImageDraw {
                    image: &image,
                    transform,
                    opacity: 1.0,
                }),
                previous: None,
                overlays: &[],
                dirty: None,
            };
            assert_eq!(
                renderer.render(&frame).expect("full layered cpu render"),
                RenderOutcome::Presented
            );

            let mut dirty = Frame {
                width: 8,
                height: 8,
                background: [0, 0, 0, 0],
                image: Some(ImageDraw {
                    image: &image,
                    transform,
                    opacity: 0.5,
                }),
                previous: None,
                overlays: &[],
                dirty: Some((2, 2, 2, 2)),
            };
            assert_eq!(
                renderer.render(&dirty).expect("dirty layered cpu render"),
                RenderOutcome::Presented
            );
            let snapshot = renderer
                .debug_presenter_snapshot()
                .expect("cpu DIB snapshot");
            let px = |x: u32, y: u32| -> [u8; 4] {
                let i = ((y * 8 + x) * 4) as usize;
                [
                    snapshot[i],
                    snapshot[i + 1],
                    snapshot[i + 2],
                    snapshot[i + 3],
                ]
            };
            // Dirty rect (2,2,2,2) got the 50%-opacity blue recomposition.
            assert_eq!(px(2, 2), [128, 0, 0, 128]);
            assert_eq!(px(3, 3), [128, 0, 0, 128]);
            // Outside the dirty rect the DIB keeps the previous full compose.
            assert_eq!(px(4, 3), [255, 0, 0, 255]);
            assert_eq!(px(2, 5), [255, 0, 0, 255]);
            assert_eq!(px(0, 0), [0, 0, 0, 0]);

            // Fully off-surface dirty rect is a no-op and stays Presented.
            dirty.dirty = Some((100, 100, 2, 2));
            assert_eq!(
                renderer.render(&dirty).expect("outside dirty cpu render"),
                RenderOutcome::Presented
            );

            // After resize, a dirty frame forces a full recomposition/present.
            renderer.resize(4, 4).expect("cpu dirty resize");
            let mut after_resize = Frame {
                width: 4,
                height: 4,
                background: [10, 20, 30, 255],
                image: None,
                previous: None,
                overlays: &[],
                dirty: Some((1, 1, 1, 1)),
            };
            assert_eq!(
                renderer.render(&after_resize).expect("resize force full"),
                RenderOutcome::Presented
            );
            after_resize.dirty = None;
            assert_eq!(
                renderer.render(&after_resize).expect("post resize full"),
                RenderOutcome::Presented
            );
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn fallback_on_cpu_just_resizes() {
        let mut renderer = Renderer::new_cpu(HWND::default(), 4, 4).expect("cpu init");
        renderer
            .fallback_to_cpu(HWND::default(), 2, 2)
            .expect("fallback");
        assert!(!renderer.is_gpu());
        assert_eq!((renderer.width, renderer.height), (2, 2));
    }

    include!("hidden_smoke_tests.rs");
