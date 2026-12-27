    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    fn full_plan(width: u32, height: u32) -> TilePlan {
        TilePlan {
            src_x: 0,
            src_y: 0,
            src_w: width,
            src_h: height,
            pad_x: 0,
            pad_y: 0,
            pad_w: width,
            pad_h: height,
        }
    }

    #[test]
    fn image_quad_identity_and_rotation_match_cpu() {
        let t = ViewTransform {
            scale: 1.0,
            pan: [0.0, 0.0],
            rotation: 1,
        };
        let quad = tile_quad(2, 2, 2, 2, &t, &full_plan(2, 2));
        // Rotated 90 degrees clockwise: source top-left lands top-right.
        assert!(close(quad[0].0, 2.0) && close(quad[0].1, 0.0));
        assert!(close(quad[1].0, 2.0) && close(quad[1].1, 2.0));
        assert!(close(quad[2].0, 0.0) && close(quad[2].1, 2.0));
        assert!(close(quad[3].0, 0.0) && close(quad[3].1, 0.0));
        assert_eq!(quad[0].2, 0.0);
        assert_eq!(quad[0].3, 0.0);
    }

    #[test]
    fn image_quad_applies_scale_and_pan() {
        let t = ViewTransform {
            scale: 2.0,
            pan: [10.0, -5.0],
            rotation: 0,
        };
        let quad = tile_quad(100, 80, 4, 6, &t, &full_plan(4, 6));
        let cx = 50.0 + 10.0;
        let cy = 40.0 - 5.0;
        assert!(close(quad[0].0, cx - 4.0) && close(quad[0].1, cy - 6.0));
        assert!(close(quad[2].0, cx + 4.0) && close(quad[2].1, cy + 6.0));
    }

    #[test]
    fn clipped_overlay_quad_adjusts_uvs() {
        let overlay = OverlayLayer::new(-2, -1, 4, 3, vec![0u8; 4 * 3 * 4]);
        let quad = clipped_overlay_quad(&overlay, 1, 1).expect("partially visible");
        // Visible client rect is (0,0)-(1,1); overlay source starts at (2,1).
        assert!(close(quad[0].0, 0.0) && close(quad[0].1, 0.0));
        assert!(close(quad[0].2, 0.5) && close(quad[0].3, 1.0 / 3.0));
        assert!(close(quad[2].0, 1.0) && close(quad[2].1, 1.0));
        assert!(close(quad[2].2, 0.75) && close(quad[2].3, 2.0 / 3.0));

        let offscreen = OverlayLayer::new(5, 5, 2, 2, vec![0u8; 16]);
        assert!(clipped_overlay_quad(&offscreen, 4, 4).is_none());
    }

    #[test]
    fn plan_tiles_small_image_is_single_texture() {
        assert_eq!(plan_tiles(4, 4, 4), vec![full_plan(4, 4)]);
        assert_eq!(plan_tiles(3, 4, 4), vec![full_plan(3, 4)]);
        assert_eq!(plan_tiles(4, 3, 4), vec![full_plan(4, 3)]);
        assert!(plan_tiles(4, 6, 4).len() > 1);
        assert!(plan_tiles(0, 4, 4).is_empty());
    }

    #[test]
    fn plan_tiles_partitions_large_image_with_halos() {
        let width = 5;
        let height = 3;
        let max_dim = 4;
        let plans = plan_tiles(width, height, max_dim);
        assert_eq!(plans.len(), 6); // 3 columns x 2 rows (inner tile span = 2)

        let mut covered = vec![0u8; (width * height) as usize];
        for plan in &plans {
            assert!(plan.pad_w <= max_dim, "padded width {} exceeds max", plan.pad_w);
            assert!(plan.pad_h <= max_dim, "padded height {} exceeds max", plan.pad_h);
            assert!(plan.pad_x <= plan.src_x);
            assert!(plan.pad_y <= plan.src_y);
            assert!(plan.pad_x + plan.pad_w >= plan.src_x + plan.src_w);
            assert!(plan.pad_y + plan.pad_h >= plan.src_y + plan.src_h);
            assert!(plan.src_x + plan.src_w <= width);
            assert!(plan.src_y + plan.src_h <= height);
            // Internal edges get a 1-texel halo.
            if plan.src_x > 0 {
                assert_eq!(plan.pad_x, plan.src_x - 1);
            }
            if plan.src_y > 0 {
                assert_eq!(plan.pad_y, plan.src_y - 1);
            }
            for y in plan.src_y..plan.src_y + plan.src_h {
                for x in plan.src_x..plan.src_x + plan.src_w {
                    covered[(y * width + x) as usize] += 1;
                }
            }
        }
        assert!(covered.iter().all(|&count| count == 1), "tiles must partition source once");

        // Example halo UV span for the middle column tile at (2,0)-(4,2).
        let middle = plans.iter().find(|p| p.src_x == 2 && p.src_y == 0).unwrap();
        let (u0, v0, u1, v1) = tile_uv_rect(middle);
        assert!(close(u0, 0.25) && close(u1, 0.75));
        assert!(close(v0, 0.0) && close(v1, 2.0 / 3.0));
    }

    #[test]
    fn tiled_quads_partition_full_image_quad() {
        let width = 5;
        let height = 3;
        let plans = plan_tiles(width, height, 4);
        for rotation in 0..=3u8 {
            let t = ViewTransform {
                scale: 2.0,
                pan: [3.0, -2.0],
                rotation,
            };
            let full_plan_local = full_plan(width, height);
            let full_quad = tile_quad(20, 16, width, height, &t, &full_plan_local);
            let (mut min_x, mut max_x) = (f32::MAX, f32::MIN);
            let (mut min_y, mut max_y) = (f32::MAX, f32::MIN);
            for (x, y, _, _) in full_quad {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }

            let (mut tile_min_x, mut tile_max_x) = (f32::MAX, f32::MIN);
            let (mut tile_min_y, mut tile_max_y) = (f32::MAX, f32::MIN);
            let mut area = 0.0f32;
            for plan in &plans {
                let quad = tile_quad(20, 16, width, height, &t, plan);
                // Every tile quad is an axis-aligned rectangle after quarter turns:
                // exactly two distinct x values and two distinct y values, each
                // appearing twice.
                let mut xs = [quad[0].0, quad[1].0, quad[2].0, quad[3].0];
                let mut ys = [quad[0].1, quad[1].1, quad[2].1, quad[3].1];
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
                ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
                assert!(close(xs[0], xs[1]), "rot {rotation} tile xs {xs:?}");
                assert!(close(xs[2], xs[3]), "rot {rotation} tile xs {xs:?}");
                assert!(xs[0] < xs[2], "rot {rotation} tile x span");
                assert!(close(ys[0], ys[1]), "rot {rotation} tile ys {ys:?}");
                assert!(close(ys[2], ys[3]), "rot {rotation} tile ys {ys:?}");
                assert!(ys[0] < ys[2], "rot {rotation} tile y span");

                tile_min_x = tile_min_x.min(xs[0]);
                tile_max_x = tile_max_x.max(xs[3]);
                tile_min_y = tile_min_y.min(ys[0]);
                tile_max_y = tile_max_y.max(ys[3]);

                let w = xs[3] - xs[0];
                let h = ys[3] - ys[0];
                let (expect_w, expect_h) = if rotation % 2 == 0 {
                    (plan.src_w, plan.src_h)
                } else {
                    (plan.src_h, plan.src_w)
                };
                assert!(
                    close(w, expect_w as f32 * 2.0),
                    "rot {rotation} tile width {w}"
                );
                assert!(
                    close(h, expect_h as f32 * 2.0),
                    "rot {rotation} tile height {h}"
                );
                area += w * h;
            }
            assert!(close(tile_min_x, min_x) && close(tile_max_x, max_x));
            assert!(close(tile_min_y, min_y) && close(tile_max_y, max_y));
            assert!(close(area, (width as f32 * 2.0) * (height as f32 * 2.0)));

            // Adjacent tiles inside the same tile row share exact screen edges.
            if rotation == 0 {
                for row in 0..2usize {
                    let left = tile_quad(20, 16, width, height, &t, &plans[row * 3]);
                    let right = tile_quad(20, 16, width, height, &t, &plans[row * 3 + 1]);
                    assert!(close(left[1].0, right[0].0));
                    assert!(close(left[1].1, right[0].1));
                }
            }
        }
    }

    #[test]
    fn tile_quad_uvs_include_bilinear_halo() {
        let plan = TilePlan {
            src_x: 2,
            src_y: 0,
            src_w: 2,
            src_h: 2,
            pad_x: 1,
            pad_y: 0,
            pad_w: 4,
            pad_h: 3,
        };
        let t0 = ViewTransform {
            scale: 1.0,
            pan: [0.0, 0.0],
            rotation: 0,
        };
        let quad = tile_quad(10, 10, 5, 3, &t0, &plan);
        let (u0, v0, u1, v1) = tile_uv_rect(&plan);
        assert!(close(quad[0].2, u0) && close(quad[2].2, u1));
        assert!(close(quad[0].3, v0) && close(quad[2].3, v1));
        // Halo on left/right shrinks the inner UV span to 2/4; top halo expands to 2/3.
        assert!(close(u0, 0.25) && close(u1, 0.75));
        assert!(close(v0, 0.0) && close(v1, 2.0 / 3.0));
    }

    #[test]
    fn visible_tiles_select_viewport_and_dirty_subset() {
        let plans = plan_tiles(8, 4, 4); // 4 columns x 2 rows of 2x2 inner tiles
        assert_eq!(plans.len(), 8);
        let fit = ViewTransform {
            scale: 1.0,
            pan: [0.0, 0.0],
            rotation: 0,
        };
        // Fit in an 8x4 viewport shows every tile.
        let all = visible_tile_indices(
            &plans,
            8,
            4,
            8,
            4,
            &fit,
            PixelRect::full(8, 4),
        );
        assert_eq!(all, vec![0, 1, 2, 3, 4, 5, 6, 7]);

        // In a 4x4 viewport centered on the image, source x in 2..6 is visible:
        // tile columns 1 and 2 in both tile rows.
        let subset = visible_tile_indices(
            &plans,
            4,
            4,
            8,
            4,
            &fit,
            PixelRect::full(4, 4),
        );
        assert_eq!(subset, vec![1, 2, 5, 6]);

        // A dirty clip at screen (2..4, 0..2) maps to source x 4..6, y 0..2:
        // only the top-row tile in column 2 (tile row 1 starts at screen y 2).
        let dirty_clip = PixelRect { x: 2, y: 0, w: 2, h: 2 };
        let visible = visible_tile_indices(&plans, 4, 4, 8, 4, &fit, dirty_clip);
        assert_eq!(visible, vec![2]);

        // A full-height dirty clip in screen x 2..4 selects column 2 in both rows.
        let full_height_clip = PixelRect { x: 2, y: 0, w: 2, h: 4 };
        let visible = visible_tile_indices(&plans, 4, 4, 8, 4, &fit, full_height_clip);
        assert_eq!(visible, vec![2, 6]);

        // Panning right-edge content into view reuses the other tile columns.
        let panned = ViewTransform {
            scale: 1.0,
            pan: [-2.0, 0.0],
            rotation: 0,
        };
        let visible = visible_tile_indices(
            &plans,
            4,
            4,
            8,
            4,
            &panned,
            PixelRect::full(4, 4),
        );
        assert_eq!(visible, vec![2, 3, 6, 7]);

        // Rotation by 90 degrees swaps the image's screen dimensions to 4x8;
        // in a matching 4x8 viewport every tile is visible again.
        let rotated = ViewTransform {
            scale: 1.0,
            pan: [0.0, 0.0],
            rotation: 1,
        };
        let visible = visible_tile_indices(
            &plans,
            4,
            8,
            8,
            4,
            &rotated,
            PixelRect::full(4, 8),
        );
        assert_eq!(visible.len(), 8);

        // Empty clip or zero scale selects nothing.
        assert!(visible_tile_indices(&plans, 8, 4, 8, 4, &fit, PixelRect::empty()).is_empty());
        let zero = ViewTransform {
            scale: 0.0,
            pan: [0.0, 0.0],
            rotation: 0,
        };
        assert!(visible_tile_indices(&plans, 8, 4, 8, 4, &zero, PixelRect::full(8, 4)).is_empty());
    }

    #[test]
    fn cache_budgets_clamp_to_adapter_vram_fraction() {
        let defaults = (IMAGE_CACHE_BUDGET_BYTES, OVERLAY_CACHE_BUDGET_BYTES);
        assert_eq!(clamp_cache_budgets(None), defaults);
        assert_eq!(clamp_cache_budgets(Some(0)), defaults);

        let mib = 1024 * 1024u64;
        // 64 MiB local budget: image budget = 16 MiB, overlay budget = 8 MiB.
        let (image, overlay) = clamp_cache_budgets(Some(64 * mib));
        assert_eq!(image, 16 * mib as usize);
        assert_eq!(overlay, 8 * mib as usize);
        assert!(image <= IMAGE_CACHE_BUDGET_BYTES && overlay <= OVERLAY_CACHE_BUDGET_BYTES);

        // Huge budget: defaults cap the budgets.
        let (image, overlay) = clamp_cache_budgets(Some(4096 * mib));
        assert_eq!((image, overlay), defaults);

        // Tiny positive budget still yields non-zero, clamped budgets.
        let (image, overlay) = clamp_cache_budgets(Some(3));
        assert!(image >= 1 && image <= 1);
        assert!(overlay >= 1 && overlay <= 1);
    }

    #[test]
    fn mip_chain_bytes_estimates_full_chain() {
        assert_eq!(mip_chain_bytes(0, 4), 0);
        assert_eq!(mip_chain_bytes(1, 1), 4);
        assert_eq!(mip_chain_bytes(4, 4), 4 * (16 + 4 + 1));
        assert_eq!(mip_chain_bytes(5, 3), 4 * (15 + 2 + 1));
        assert_eq!(mip_chain_bytes(8, 4), 4 * (32 + 8 + 2 + 1));
        let base = 4096usize * 4096 * 4;
        let chain = mip_chain_bytes(4096, 4096);
        assert!(chain > base);
        assert!(chain < base * 4 / 3 + 4);
        assert_eq!(overlay_bytes(10, 5), 200);
    }

    #[test]
    fn byte_lru_enforces_budget_and_lru_order() {
        let mut cache: ByteLruCache<u32, u32> = ByteLruCache::new(100);
        cache.insert(1, 10, 40).unwrap();
        cache.insert(2, 20, 40).unwrap();
        assert_eq!(cache.bytes(), 80);
        assert_eq!(cache.get(&1).copied(), Some(10)); // touch 1; 2 is now oldest
        cache.insert(3, 30, 40).unwrap(); // evicts 2 to stay within 100
        assert_eq!(cache.bytes(), 80);
        assert!(cache.bytes() <= cache.budget());
        assert!(cache.get(&2).is_none());
        assert_eq!(cache.get(&1).copied(), Some(10));
        assert_eq!(cache.get(&3).copied(), Some(30));

        // An entry larger than the whole budget is rejected without evicting
        // or exceeding the budget.
        assert!(cache.insert(4, 40, 101).is_err());
        assert!(cache.bytes() <= cache.budget());
        assert!(cache.get(&4).is_none());

        // Exact fit and replacement accounting.
        cache.insert(5, 50, 20).unwrap(); // 80 + 20 = 100 exact
        assert_eq!(cache.bytes(), 100);
        assert_eq!(cache.len(), 3);
        cache.insert(5, 55, 30).unwrap(); // replace 20-byte entry with 30 bytes
        // Removing the old 20 bytes leaves 80; adding 30 evicts the oldest
        // remaining 40-byte entry, ending at 40 + 30 = 70 bytes (<= 100).
        assert_eq!(cache.bytes(), 70);
        assert_eq!(cache.len(), 2);
        assert!(cache.bytes() <= 100);

        // remove_where invalidation frees exactly the removed bytes.
        cache.remove_where(|key| *key == 5);
        assert_eq!(cache.bytes(), 40);
        assert!(cache.get(&5).is_none());
    }

    #[test]
    fn byte_lru_many_entries_never_exceeds_budget() {
        let mut cache: ByteLruCache<u32, u32> = ByteLruCache::new(256);
        for key in 0..100u32 {
            let cost = 7 + (key as usize % 13) * 5;
            let _ = cache.insert(key, key, cost);
            assert!(cache.bytes() <= 256, "bytes {} exceeded budget", cache.bytes());
        }
        // Touching an old key should keep it while evicting another.
        let _ = cache.get(&99);
        assert!(cache.get(&99).is_some());
    }

    #[test]
    fn overlay_cache_key_invalidates_on_content_change() {
        let mut data = vec![0u8; 4 * 3 * 4];
        let a = OverlayLayer::new(2, 3, 4, 3, data.clone());
        let b = OverlayLayer::new(7, 8, 4, 3, data.clone());
        // Position is not part of the texture key.
        assert_eq!(overlay_key(&a), overlay_key(&b));

        // Flip a single byte at the very end: full hash must detect it.
        let last = data.len() - 1;
        data[last] = 1;
        let c = OverlayLayer::new(2, 3, 4, 3, data.clone());
        assert_ne!(overlay_key(&a), overlay_key(&c));

        // Same content with a fresh allocation still reuses the cached texture.
        let d = OverlayLayer::new(2, 3, 4, 3, data.clone());
        assert_eq!(overlay_key(&c), overlay_key(&d));

        // Different dimensions never collide even with identical bytes.
        let e = OverlayLayer::new(2, 3, 3, 4, data);
        assert_ne!(overlay_key(&c), overlay_key(&e));
    }

    #[test]
    fn image_key_change_on_same_allocation_invalidates_tiles() {
        let mut image = ImageBuffer::filled(4, 4, [1, 2, 3, 255]);
        let old_key = image_key(&image);
        image.data[0] = 99; // in-place content change, same pointer/shape
        let new_key = image_key(&image);
        assert_ne!(old_key, new_key);
        assert!(old_key.same_source_allocation(&new_key));

        let old_tile = TileKey {
            image_key: old_key,
            tile_index: 0,
        };
        let new_tile = TileKey {
            image_key: new_key,
            tile_index: 0,
        };
        assert_ne!(old_tile, new_tile);
        assert!(
            old_tile.image_key.same_source_allocation(&new_tile.image_key)
                && old_tile.image_key != new_tile.image_key
        );

        let other = ImageBuffer::filled(4, 4, [1, 2, 3, 255]);
        let other_key = image_key(&other);
        assert!(!old_key.same_source_allocation(&other_key) || old_key.ptr == other_key.ptr);
    }
