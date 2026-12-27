    use super::*;
    use crate::model::ImageBuffer;

    fn opaque_bgra(b: u8, g: u8, r: u8) -> [u8; 4] {
        [b, g, r, 255]
    }

    fn pixel(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * width + x) * 4) as usize;
        [
            buf[index],
            buf[index + 1],
            buf[index + 2],
            buf[index + 3],
        ]
    }

    fn render_frame(frame: &Frame<'_>) -> Vec<u8> {
        let len = checked_pixel_len(frame.width, frame.height).unwrap();
        let mut out = vec![0u8; len];
        rasterize_into(frame.width, frame.height, frame, &mut out).expect("rasterize");
        out
    }

    fn draw<'a>(image: &'a ImageBuffer, opacity: f32) -> ImageDraw<'a> {
        ImageDraw {
            image,
            transform: ViewTransform {
                scale: 1.0,
                pan: [0.0, 0.0],
                rotation: 0,
            },
            opacity,
        }
    }

    fn mk_frame<'a>(
        width: u32,
        height: u32,
        background: [u8; 4],
        previous: Option<ImageDraw<'a>>,
        image: Option<ImageDraw<'a>>,
        overlays: &'a [OverlayLayer],
    ) -> Frame<'a> {
        Frame {
            width,
            height,
            background,
            image,
            previous,
            overlays,
            dirty: None,
        }
    }

    fn image_2x2() -> ImageBuffer {
        // A B
        // C D
        let mut data = Vec::new();
        for value in 1..=4u8 {
            data.extend_from_slice(&opaque_bgra(value, 0, 0));
        }
        ImageBuffer::new(2, 2, data)
    }

    #[test]
    fn identity_2x2_maps_exact_pixels() {
        let image = image_2x2();
        let frame = mk_frame(
            2,
            2,
            [0, 0, 0, 255],
            None,
            Some(draw(&image, 1.0)),
            &[],
        );
        let out = render_frame(&frame);
        assert_eq!(pixel(&out, 2, 0, 0), opaque_bgra(1, 0, 0));
        assert_eq!(pixel(&out, 2, 1, 0), opaque_bgra(2, 0, 0));
        assert_eq!(pixel(&out, 2, 0, 1), opaque_bgra(3, 0, 0));
        assert_eq!(pixel(&out, 2, 1, 1), opaque_bgra(4, 0, 0));
    }

    #[test]
    fn quarter_turn_rotations_are_clockwise() {
        let image = image_2x2();
        let expected: [[[u8; 4]; 4]; 3] = [
            // rotation 1: C A / D B
            [
                opaque_bgra(3, 0, 0),
                opaque_bgra(1, 0, 0),
                opaque_bgra(4, 0, 0),
                opaque_bgra(2, 0, 0),
            ],
            // rotation 2: D C / B A
            [
                opaque_bgra(4, 0, 0),
                opaque_bgra(3, 0, 0),
                opaque_bgra(2, 0, 0),
                opaque_bgra(1, 0, 0),
            ],
            // rotation 3: B D / A C
            [
                opaque_bgra(2, 0, 0),
                opaque_bgra(4, 0, 0),
                opaque_bgra(1, 0, 0),
                opaque_bgra(3, 0, 0),
            ],
        ];

        for rot in 1..=3u8 {
            let d = ImageDraw {
                image: &image,
                transform: ViewTransform {
                    scale: 1.0,
                    pan: [0.0, 0.0],
                    rotation: rot,
                },
                opacity: 1.0,
            };
            let frame = mk_frame(2, 2, [0, 0, 0, 255], None, Some(d), &[]);
            let out = render_frame(&frame);
            let exp = expected[(rot - 1) as usize];
            assert_eq!(pixel(&out, 2, 0, 0), exp[0], "rot {rot} (0,0)");
            assert_eq!(pixel(&out, 2, 1, 0), exp[1], "rot {rot} (1,0)");
            assert_eq!(pixel(&out, 2, 0, 1), exp[2], "rot {rot} (0,1)");
            assert_eq!(pixel(&out, 2, 1, 1), exp[3], "rot {rot} (1,1)");
        }
    }

    #[test]
    fn pan_moves_image_and_leaves_background_outside() {
        let image = image_2x2();
        for pan_x in [-1.0f32, 1.0] {
            let d = ImageDraw {
                image: &image,
                transform: ViewTransform {
                    scale: 1.0,
                    pan: [pan_x, 0.0],
                    rotation: 0,
                },
                opacity: 1.0,
            };
            let frame = mk_frame(
                4,
                2,
                [10, 20, 30, 255],
                None,
                Some(d),
                &[],
            );
            let out = render_frame(&frame);
            let bg = [30, 20, 10, 255];
            if pan_x < 0.0 {
                // Covers x in 0..2, background in 2..4.
                assert_eq!(pixel(&out, 4, 0, 0), opaque_bgra(1, 0, 0));
                assert_eq!(pixel(&out, 4, 1, 0), opaque_bgra(2, 0, 0));
                assert_eq!(pixel(&out, 4, 2, 0), bg);
                assert_eq!(pixel(&out, 4, 3, 0), bg);
                assert_eq!(pixel(&out, 4, 2, 1), bg);
            } else {
                // Covers x in 2..4, background in 0..2.
                assert_eq!(pixel(&out, 4, 0, 0), bg);
                assert_eq!(pixel(&out, 4, 1, 1), bg);
                assert_eq!(pixel(&out, 4, 2, 0), opaque_bgra(1, 0, 0));
                assert_eq!(pixel(&out, 4, 3, 1), opaque_bgra(4, 0, 0));
            }
        }
    }

    #[test]
    fn oversized_image_is_center_cropped() {
        let mut data = Vec::new();
        for y in 0..4u32 {
            for x in 0..4u32 {
                data.extend_from_slice(&opaque_bgra((y * 4 + x + 1) as u8, 0, 0));
            }
        }
        let image = ImageBuffer::new(4, 4, data);
        let frame = mk_frame(
            2,
            2,
            [0, 0, 0, 255],
            None,
            Some(draw(&image, 1.0)),
            &[],
        );
        let out = render_frame(&frame);
        // Client center maps to source pixel boundary at (2,2); each 2x2 client
        // pixel lands on source pixels (1,1), (2,1), (1,2), (2,2).
        assert_eq!(pixel(&out, 2, 0, 0), opaque_bgra(6, 0, 0));
        assert_eq!(pixel(&out, 2, 1, 0), opaque_bgra(7, 0, 0));
        assert_eq!(pixel(&out, 2, 0, 1), opaque_bgra(10, 0, 0));
        assert_eq!(pixel(&out, 2, 1, 1), opaque_bgra(11, 0, 0));
    }

    #[test]
    fn scale_two_produces_bilinear_gradient() {
        let mut data = Vec::new();
        data.extend_from_slice(&opaque_bgra(0, 0, 0));
        data.extend_from_slice(&opaque_bgra(200, 0, 0));
        let image = ImageBuffer::new(2, 1, data);
        let mut d = draw(&image, 1.0);
        d.transform.scale = 2.0;
        let frame = mk_frame(4, 1, [0, 0, 0, 255], None, Some(d), &[]);
        let out = render_frame(&frame);
        assert_eq!(pixel(&out, 4, 0, 0), opaque_bgra(0, 0, 0));
        assert_eq!(pixel(&out, 4, 1, 0), opaque_bgra(50, 0, 0));
        assert_eq!(pixel(&out, 4, 2, 0), opaque_bgra(150, 0, 0));
        assert_eq!(pixel(&out, 4, 3, 0), opaque_bgra(200, 0, 0));
    }

    #[test]
    fn transparent_background_stays_fully_transparent() {
        let out = render_frame(&mk_frame(2, 2, [0, 0, 0, 0], None, None, &[]));
        assert!(out.iter().all(|&b| b == 0), "expected all zero premul bytes");
    }

    #[test]
    fn straight_background_is_premultiplied() {
        // straight [r=200, g=100, b=50, a=128] -> premul BGRA [25, 50, 100, 128]
        let out = render_frame(&mk_frame(1, 1, [200, 100, 50, 128], None, None, &[]));
        assert_eq!(pixel(&out, 1, 0, 0), [25, 50, 100, 128]);
    }

    #[test]
    fn opacity_blends_previous_then_current() {
        let blue = ImageBuffer::filled(1, 1, opaque_bgra(255, 0, 0));
        let red = ImageBuffer::filled(1, 1, opaque_bgra(0, 0, 255));

        let render_with = |opacity: f32| {
            let mut previous = draw(&blue, 1.0);
            // The previous image is specified to be drawn opaque; its opacity is ignored.
            previous.opacity = 0.2;
            let frame = mk_frame(
                1,
                1,
                [0, 0, 0, 0],
                Some(previous),
                Some(draw(&red, opacity)),
                &[],
            );
            render_frame(&frame)
        };

        // 50% premultiplied red (128,128) over opaque blue (255,0,0,255).
        assert_eq!(pixel(&render_with(0.5), 1, 0, 0), opaque_bgra(127, 0, 128));
        assert_eq!(pixel(&render_with(1.0), 1, 0, 0), opaque_bgra(0, 0, 255));
        assert_eq!(pixel(&render_with(0.0), 1, 0, 0), opaque_bgra(255, 0, 0));

        // Out-of-range opacities clamp to 0..=1.
        assert_eq!(pixel(&render_with(1.5), 1, 0, 0), opaque_bgra(0, 0, 255));
        assert_eq!(pixel(&render_with(-1.0), 1, 0, 0), opaque_bgra(255, 0, 0));
    }

    #[test]
    fn dirty_clear_only_updates_region_and_matches_full_rerender() {
        let mut buffer = vec![0u8; checked_pixel_len(4, 2).unwrap()];
        let initial = mk_frame(4, 2, [10, 20, 30, 255], None, None, &[]);
        rasterize_into(4, 2, &initial, &mut buffer).unwrap();
        let before = buffer.clone();
        let bg = [30, 20, 10, 255];

        let mut update = mk_frame(4, 2, [255, 0, 0, 255], None, None, &[]);
        update.dirty = Some((1, 0, 2, 1));
        rasterize_into_region(
            4,
            2,
            &update,
            &mut buffer,
            PixelRect { x: 1, y: 0, w: 2, h: 1 },
        )
        .unwrap();

        let red = [0, 0, 255, 255];
        assert_eq!(pixel(&buffer, 4, 0, 0), bg);
        assert_eq!(pixel(&buffer, 4, 1, 0), red);
        assert_eq!(pixel(&buffer, 4, 2, 0), red);
        assert_eq!(pixel(&buffer, 4, 3, 0), bg);
        for x in 0..4 {
            assert_eq!(pixel(&buffer, 4, x, 1), pixel(&before, 4, x, 1));
        }

        // Inside the dirty rect the result must equal a full recomposition.
        let full = render_frame(&update);
        for y in 0..1 {
            for x in 1..3 {
                assert_eq!(pixel(&buffer, 4, x, y), pixel(&full, 4, x, y));
            }
        }
    }

    #[test]
    fn dirty_image_draw_is_clipped_to_region() {
        let image = image_2x2(); // A B / C D
        let mut buffer = vec![0u8; checked_pixel_len(4, 2).unwrap()];
        let initial = mk_frame(4, 2, [0, 0, 0, 255], None, None, &[]);
        rasterize_into(4, 2, &initial, &mut buffer).unwrap();
        let before = buffer.clone();

        // Image covers x in 1..3, y in 0..2; only (1,0) is repainted.
        let update = mk_frame(
            4,
            2,
            [0, 0, 0, 255],
            None,
            Some(draw(&image, 1.0)),
            &[],
        );
        rasterize_into_region(
            4,
            2,
            &update,
            &mut buffer,
            PixelRect { x: 1, y: 0, w: 1, h: 1 },
        )
        .unwrap();
        let full = render_frame(&update);
        assert_eq!(pixel(&buffer, 4, 1, 0), opaque_bgra(1, 0, 0));
        assert_eq!(pixel(&buffer, 4, 1, 0), pixel(&full, 4, 1, 0));
        // Neighbours outside the dirty rect keep their prior values.
        assert_eq!(pixel(&buffer, 4, 2, 0), pixel(&before, 4, 2, 0));
        assert_eq!(pixel(&buffer, 4, 1, 1), pixel(&before, 4, 1, 1));
    }

    #[test]
    fn dirty_rect_clipping_at_edges_and_empty() {
        let mut buffer = vec![0u8; checked_pixel_len(4, 2).unwrap()];
        let initial = mk_frame(4, 2, [10, 20, 30, 255], None, None, &[]);
        rasterize_into(4, 2, &initial, &mut buffer).unwrap();
        let before = buffer.clone();
        let bg = [30, 20, 10, 255];

        // Dirty rect (-2,-1,4,2) clips to (0,0,2,1).
        let update = mk_frame(4, 2, [0, 255, 0, 255], None, None, &[]);
        let clipped = PixelRect::from_dirty_clipped(4, 2, (-2, -1, 4, 2));
        assert_eq!(clipped, PixelRect { x: 0, y: 0, w: 2, h: 1 });
        rasterize_into_region(4, 2, &update, &mut buffer, clipped).unwrap();
        let green = [0, 255, 0, 255];
        assert_eq!(pixel(&buffer, 4, 0, 0), green);
        assert_eq!(pixel(&buffer, 4, 1, 0), green);
        assert_eq!(pixel(&buffer, 4, 2, 0), bg);
        assert_eq!(pixel(&buffer, 4, 0, 1), bg);
        assert_eq!(pixel(&buffer, 4, 1, 1), bg);

        // Fully outside dirty rect is a no-op.
        let snapshot = buffer.clone();
        let outside = PixelRect::from_dirty_clipped(4, 2, (10, 10, 2, 2));
        assert!(outside.is_empty());
        rasterize_into_region(4, 2, &update, &mut buffer, outside).unwrap();
        assert_eq!(buffer, snapshot);
        let _ = before;
    }

    #[test]
    fn dirty_overlay_blend_is_clipped_to_region() {
        let mut buffer = vec![0u8; checked_pixel_len(4, 2).unwrap()];
        rasterize_into(4, 2, &mk_frame(4, 2, [0, 0, 0, 0], None, None, &[]), &mut buffer).unwrap();
        let overlay = OverlayLayer::new(0, 0, 4, 2, vec![0, 0, 128, 128].repeat(8));
        let update = mk_frame(
            4,
            2,
            [0, 0, 0, 0],
            None,
            None,
            std::slice::from_ref(&overlay),
        );
        let rect = PixelRect { x: 1, y: 1, w: 2, h: 1 };
        rasterize_into_region(4, 2, &update, &mut buffer, rect).unwrap();
        assert_eq!(pixel(&buffer, 4, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&buffer, 4, 0, 1), [0, 0, 0, 0]);
        assert_eq!(pixel(&buffer, 4, 1, 1), [0, 0, 128, 128]);
        assert_eq!(pixel(&buffer, 4, 2, 1), [0, 0, 128, 128]);
        assert_eq!(pixel(&buffer, 4, 3, 1), [0, 0, 0, 0]);
        assert_eq!(pixel(&buffer, 4, 1, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn current_opacity_over_transparent_background() {
        let red = ImageBuffer::filled(1, 1, opaque_bgra(0, 0, 255));
        let current = draw(&red, 0.5);
        let frame = mk_frame(1, 1, [0, 0, 0, 0], None, Some(current), &[]);
        // Opaque red scaled by 0.5 in premultiplied space: [0, 0, 128, 128].
        assert_eq!(pixel(&render_frame(&frame), 1, 0, 0), [0, 0, 128, 128]);
    }

    #[test]
    fn overlays_blend_premultiplied_and_clip() {
        let overlay = OverlayLayer::new(
            -1,
            0,
            2,
            1,
            vec![
                0, 0, 128, 128, // semi-transparent premultiplied red
                255, 0, 0, 255, // opaque blue
            ],
        );
        let frame = mk_frame(
            2,
            1,
            [0, 0, 0, 255],
            None,
            None,
            std::slice::from_ref(&overlay),
        );
        let out = render_frame(&frame);
        assert_eq!(pixel(&out, 2, 0, 0), opaque_bgra(255, 0, 0));
        assert_eq!(pixel(&out, 2, 1, 0), opaque_bgra(0, 0, 0));

        let centered = OverlayLayer::new(
            0,
            0,
            2,
            1,
            vec![0, 0, 128, 128, 255, 0, 0, 255],
        );
        let frame = mk_frame(
            2,
            1,
            [0, 0, 0, 255],
            None,
            None,
            std::slice::from_ref(&centered),
        );
        let out = render_frame(&frame);
        assert_eq!(pixel(&out, 2, 0, 0), opaque_bgra(0, 0, 128));
        assert_eq!(pixel(&out, 2, 1, 0), opaque_bgra(255, 0, 0));
    }

    #[test]
    fn overlay_over_transparent_background_keeps_alpha() {
        let overlay = OverlayLayer::new(0, 0, 2, 1, vec![0, 0, 128, 128, 255, 0, 0, 255]);
        let frame = mk_frame(
            2,
            1,
            [0, 0, 0, 0],
            None,
            None,
            std::slice::from_ref(&overlay),
        );
        let out = render_frame(&frame);
        assert_eq!(pixel(&out, 2, 0, 0), [0, 0, 128, 128]);
        assert_eq!(pixel(&out, 2, 1, 0), [255, 0, 0, 255]);
    }

    #[test]
    fn overlays_composite_in_order() {
        let first = OverlayLayer::new(0, 0, 1, 1, opaque_bgra(255, 0, 0).to_vec());
        let second = OverlayLayer::new(0, 0, 1, 1, vec![0, 0, 128, 128]);
        let overlays = [first, second];
        let frame = mk_frame(
            1,
            1,
            [0, 0, 0, 255],
            None,
            None,
            &overlays,
        );
        let out = render_frame(&frame);
        // Premultiplied 50% red over opaque blue:
        //   blue  = 0 + 255*(1 - 128/255) = 127
        //   red   = 128 + 0 = 128
        //   alpha = 255
        assert_eq!(pixel(&out, 1, 0, 0), opaque_bgra(127, 0, 128));
    }

    #[test]
    fn zero_size_and_invalid_inputs_are_safe() {
        let mut out = Vec::new();
        let zero = mk_frame(0, 0, [1, 2, 3, 4], None, None, &[]);
        rasterize_into(0, 0, &zero, &mut out).expect("zero raster");
        assert!(out.is_empty());

        let mismatched = mk_frame(2, 2, [0, 0, 0, 255], None, None, &[]);
        assert!(rasterize_into(1, 1, &mismatched, &mut [0u8; 4]).is_err());

        let bad_image = ImageBuffer {
            width: 2,
            height: 2,
            data: vec![0u8; 4],
        };
        let bad_draw = draw(&bad_image, 1.0);
        let f = mk_frame(2, 2, [0, 0, 0, 255], None, Some(bad_draw), &[]);
        assert!(rasterize_into(2, 2, &f, &mut [0u8; 16]).is_err());

        let good = ImageBuffer::filled(1, 1, opaque_bgra(1, 1, 1));
        let bad_previous = draw(&bad_image, 1.0);
        let f = mk_frame(2, 2, [0, 0, 0, 255], Some(bad_previous), None, &[]);
        assert!(rasterize_into(2, 2, &f, &mut [0u8; 16]).is_err());

        let bad_opacity = draw(&good, f32::NAN);
        let f = mk_frame(1, 1, [0, 0, 0, 255], None, Some(bad_opacity), &[]);
        assert!(rasterize_into(1, 1, &f, &mut [0u8; 4]).is_err());

        let bad_overlay = OverlayLayer {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
            data: vec![0u8; 4],
        };
        let f = mk_frame(
            2,
            2,
            [0, 0, 0, 255],
            None,
            None,
            std::slice::from_ref(&bad_overlay),
        );
        assert!(rasterize_into(2, 2, &f, &mut [0u8; 16]).is_err());

        let nan_frame = Frame {
            width: 1,
            height: 1,
            background: [0, 0, 0, 255],
            image: Some(ImageDraw {
                image: &ImageBuffer::filled(1, 1, opaque_bgra(1, 1, 1)),
                transform: ViewTransform {
                    scale: f32::NAN,
                    pan: [0.0, 0.0],
                    rotation: 0,
                },
                opacity: 1.0,
            }),
            previous: None,
            overlays: &[],
            dirty: None,
        };
        assert!(rasterize_into(1, 1, &nan_frame, &mut [0u8; 4]).is_err());
    }

    #[test]
    fn map_dest_to_source_matches_rotation() {
        let t = ViewTransform {
            scale: 1.0,
            pan: [0.0, 0.0],
            rotation: 1,
        };
        let (u, v) = map_dest_to_source(0.5, 0.5, 2, 2, 2, 2, &t);
        assert!((u - 0.5).abs() < 1e-6 && (v - 1.5).abs() < 1e-6);
    }
