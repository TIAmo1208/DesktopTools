//! 同一个 HWND 内，按内容身份保留卡面像素；布局/命中与动画时钟仍属于调用者。
use super::*;
use crate::native_ui::render::typography::FontGeneration;

/// 自底向顶的一层；内容在局部 DIP 中绘制，不拉伸。位置/整体透明度是合成属性。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::native_ui::render) struct StableLayer
{
    pub id: String,
    pub rect: Rect,
    pub list: DrawList,
    pub opacity: f32,
}

/// 每张卡仅保留最后成功发布的像素，不跨宿主或设备共享。
pub(super) struct LayerTree
{
    /// 实际解析字族与私有字体源的身份代次；同名同族但字节变化也必须重光栅化。
    font: FontGeneration,
    cards: Vec<(StableLayer, IDCompositionSurface, IDCompositionVisual)>,
}

/// 只比较光栅输入，不把位置和透明度计入。
fn same_raster(old: &StableLayer, new: &StableLayer) -> bool
{
    old.id == new.id && old.rect.width == new.rect.width && old.rect.height == new.rect.height && old.list == new.list
}

/// 改已声明的合成属性，不碰文字或卡片表面；反向使用也用于撤销未发布的批次。
fn set_pose(devices: &Devices, visual: &IDCompositionVisual, old: (f32, f32, f32), new: (f32, f32, f32), scale: f32) -> Result<()>
{
    unsafe {
        if old.0 != new.0 { stage("SetOffsetX(layer)", visual.SetOffsetX2(new.0 * scale))?; }
        if old.1 != new.1 { stage("SetOffsetY(layer)", visual.SetOffsetY2(new.1 * scale))?; }
        if old.2 != new.2
        {
            if new.2 == 1. { stage("SetEffect(opaque)", visual.SetEffect(None))?; }
            else
            {
                let opacity = stage("CreateEffectGroup(layer)", devices.composition.CreateEffectGroup())?;
                stage("SetOpacity(layer)", opacity.SetOpacity2(new.2))?;
                stage("SetEffect(layer)", visual.SetEffect(&opacity))?;
            }
        }
    }
    Ok(())
}

fn pose(layer: &StableLayer) -> (f32, f32, f32) { (layer.rect.x, layer.rect.y, layer.opacity) }

impl SurfaceHost
{
    pub(in crate::native_ui::render) fn last_layer(&self, id: &str) -> Option<&StableLayer> { self.layers.as_ref()?.cards.iter().find(|(layer,_,_)| layer.id == id).map(|(layer,_,_)| layer) }

    /// 候选树在挂上 HWND 前完成绘制；Commit 失败须撤回 SetRoot，避免被同设备下一次提交带上。
    pub(super) fn publish_root(&mut self, devices: &Devices, visual: IDCompositionVisual) -> FrameResult<()>
    {
        stage("SetRoot(candidate)", unsafe { self.target.SetRoot(&visual) })?;
        if let Err(error) = measured_commit(devices)
        {
            return finished(Err(error.into()), stage("恢复旧 SetRoot", unsafe { self.target.SetRoot(&self.visual) }));
        }
        self.visual = visual;
        Ok(())
    }

    /// 平移和淡化只更新 visual，稳定图层不调用 Painter。返回实际绘制像素总量（不等于更新包围盒）。
    pub(in crate::native_ui::render) fn submit_layers(&mut self, geometry: HostGeometry, painter: &mut Painter, devices: &Devices, layers: &[StableLayer]) -> FrameResult<PaintOutcome>
    {
        let bounds = surface_bounds(geometry).map_err(FrameFailure::Content)?;
        let generation = painter.refresh_font_generation();
        let prev = self.layers.as_mut().filter(|t| self.geometry.dpi == geometry.dpi && t.font == generation && surface_bounds(self.geometry).ok() == Some(bounds));
        let scale = geometry.dpi.scale();
        let mut ids = std::collections::HashSet::with_capacity(layers.len());
        for layer in layers
        {
            let r = layer.rect;
            if layer.id.is_empty() || !ids.insert(&layer.id) || !(0.0..=1.0).contains(&layer.opacity) || ![r.x, r.y, r.width, r.height].iter().all(|n| (n * scale).is_finite()) || r.width <= 0. || r.height <= 0.
            {
                return Err(FrameFailure::Content(Error::new(E_INVALIDARG, "图层身份、位置、尺寸或透明度无效")));
            }
            validate_list(&layer.list).map_err(FrameFailure::Content)?;
        }
        // 常见滚动：身份、顺序和尺寸都没变，原 visual 上只写变化属性。错误时按逆序撤回未提交的属性。
        if let Some(tree) = prev.as_deref() && tree.cards.len() == layers.len() && tree.cards.iter().zip(layers).all(|((old, _, _), new)| same_raster(old, new))
        {
            if tree.cards.iter().zip(layers).all(|((old, _, _), new)| pose(old) == pose(new))
            {
                self.geometry = geometry;
                return Ok(PaintOutcome::default());
            }
            let mut touched = 0;
            let change = (|| {
                for ((old, _, visual), new) in tree.cards.iter().zip(layers)
                {
                    touched += 1;
                    set_pose(devices, visual, pose(old), pose(new), scale)?;
                }
                measured_commit(devices)
            })();
            if let Err(error) = change
            {
                let mut failure = Err(error.into());
                for ((old, _, visual), new) in tree.cards[..touched].iter().zip(&layers[..touched]).rev()
                {
                    failure = finished(failure, set_pose(devices, visual, pose(new), pose(old), scale));
                }
                return failure;
            }
            for ((old, _, _), new) in prev.unwrap().cards.iter_mut().zip(layers) { old.rect = new.rect; old.opacity = new.opacity; }
            self.geometry = geometry;
            return Ok(PaintOutcome { commits: 1, ..Default::default() });
        }
        let root = stage("CreateVisual(layer root)", unsafe { devices.composition.CreateVisual() })?;
        let mut cards = Vec::with_capacity(layers.len());
        let mut outcome = PaintOutcome::default();
        for layer in layers
        {
            let r = layer.rect;
            let cached = prev.as_deref().and_then(|tree| tree.cards.iter().find(|(old, _, _)| same_raster(old, layer)));
            let surface = if let Some((_, surface, _)) = cached
            {
                surface.clone()
            }
            else
            {
                let px = crate::native_ui::render::geometry::dip_rect_to_pixels(&Rect::new(0., 0., r.width, r.height), geometry.dpi);
                let surface = stage("CreateSurface(layer)", unsafe { devices.composition.CreateSurface(px.width() as u32, px.height() as u32, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_PREMULTIPLIED) })?;
                outcome.rasters += 1;
                outcome.raster_pixels += paint_update(&surface, px, px, geometry.dpi, painter, devices, &layer.list)?.raster_pixels;
                surface
            };
            let visual = stage("CreateVisual(layer)", unsafe { devices.composition.CreateVisual() })?;
            unsafe {
                stage("SetContent(layer)", visual.SetContent(&surface))?;
                set_pose(devices, &visual, (0., 0., 1.), pose(layer), scale)?;
                stage("AddVisual(layer)", root.AddVisual(&visual, true, None))?;
            }
            cards.push((layer.clone(), surface, visual));
        }
        self.publish_root(devices, root)?;
        self.layers = Some(LayerTree { font: generation, cards });
        self.geometry = geometry;
        self.current = None;
        self.back = None;
        self.surface_size = None;
        Ok(PaintOutcome { commits: 1, ..outcome })
    }
}

#[cfg(test)]
mod tests
{
    use super::*;
    use crate::native_ui::render::draw::{TextAlign, dirty_region};

    /// 同一 96 DPI 场景走原平面补丁和分层，比较应用侧事务，不显示窗口或接管桌面。
    #[test]
    fn stable_layer_motion_reuses_raster_and_text() -> Result<()>
    {
        let _apt = ComApartment::enter()?;
        let devices = Devices::with_driver(windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP)?;
        let mut painter = Painter::new()?;
        let geometry = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 128, 96), DpiScale::new(96));
        let hwnd = create_host_window(HINSTANCE(unsafe { GetModuleHandleW(None) }?.0), geometry, "HiddenLayerTest")?;
        let _owned = DemoWindows { hwnds: vec![hwnd] };
        let mut host = SurfaceHost::attach(hwnd, geometry, &devices.composition)?;
        let label = |text: &str| {
            let mut list = DrawList::new();
            list.push(DrawCommand::Caption { rect: Rect::new(0., 0., 64., 28.), text: text.into(), size: 14., weight: 400, align: TextAlign::Start, color: Color(0xffffffff) });
            list
        };
        let mut cards = [StableLayer { id: "a".into(), rect: Rect::new(0., 0., 64., 28.), list: label("甲"), opacity: 1. }, StableLayer { id: "b".into(), rect: Rect::new(0., 32., 64., 28.), list: label("乙"), opacity: 1. }];
        let flat = |cards: &[StableLayer]| {
            let mut list = DrawList::new();
            for c in cards { list.append(&c.list.translated(c.rect.x, c.rect.y)); }
            list
        };
        let before = flat(&cards);
        host.submit(geometry, &mut painter, &devices, &before, None)?;
        cards[0].rect.x = 8.;
        let after = flat(&cards);
        let (_, dirty) = dirty_region(&before, &after, Rect::new(0., 0., 128., 96.));
        let layouts = painter.layout_requests;
        let flat_move = host.submit(geometry, &mut painter, &devices, &after, dirty)?;
        let flat_layouts = painter.layout_requests - layouts;
        assert!(flat_layouts > 0 && flat_move.raster_pixels > 0);
        cards[0].rect.x = 0.;
        let warm = host.submit_layers(geometry, &mut painter, &devices, &cards)?;
        assert_eq!((warm.rasters, warm.raster_pixels, warm.commits), (2, 2 * 64 * 28, 1));
        cards[0].rect.x = 8.;
        let layouts = painter.layout_requests;
        let moved = host.submit_layers(geometry, &mut painter, &devices, &cards)?;
        assert_eq!((moved.rasters, moved.raster_pixels, painter.layout_requests - layouts, moved.commits), (0, 0, 0, 1));
        cards[1].opacity = 0.5;
        let faded = host.submit_layers(geometry, &mut painter, &devices, &cards)?;
        assert_eq!((faded.rasters, faded.commits), (0, 1));
        let still = host.submit_layers(geometry, &mut painter, &devices, &cards)?;
        assert_eq!((still.commits, still.rasters), (0, 0));
        cards[1].list = label("丙");
        let patch = host.submit_layers(geometry, &mut painter, &devices, &cards)?;
        assert_eq!((patch.rasters, patch.raster_pixels), (1, 64 * 28));
        let scaled = HostGeometry::for_work_area(geometry.work_area, DpiScale::new(120));
        assert_eq!(host.submit_layers(scaled, &mut painter, &devices, &cards)?.raster_pixels, 2 * 80 * 35);
        let before_font = painter.font_generation();
        assert!(painter.set_family("SimSun")?, "测试字族应与默认字族不同");
        assert_ne!(before_font, painter.font_generation(), "换实际字族必须换字体代次");
        let regenerated = host.submit_layers(scaled, &mut painter, &devices, &cards)?;
        assert_eq!(regenerated.rasters, 2, "字体代次变化必须丢弃旧图层像素并重光栅化");
        assert_eq!(host.submit_layers(scaled, &mut painter, &devices, &cards)?.rasters, 0, "同代次同内容仍复用");
        let flat_again = host.submit(geometry, &mut painter, &devices, &after, dirty)?;
        assert!(flat_again.full);
        eprintln!("WARP hidden HWND 96 DPI: flat move layout_requests={flat_layouts} area={} commits={}; retained move layout_requests=0 area={} commits={}; idle commits={}; retained BGRA content=2×64×28×4 bytes, excluding DComp allocation overhead", flat_move.raster_pixels, flat_move.commits, moved.raster_pixels, moved.commits, still.commits);
        Ok(())
    }
}
