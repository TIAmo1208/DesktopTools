//! 每个原生表面只记最后成功发布的内容。没有全局时钟、锁或跨线程设备。
pub(super) mod device_loss;

use super::{draw::{DrawList, Rect, dirty_regions, union_rect}, geometry::HostGeometry};

/// HWND 所有者持有；更换设备或切换合成树时丢弃原基线。
#[derive(Default)]
pub(super) struct SurfaceFrames(Option<(HostGeometry, DrawList)>);

impl SurfaceFrames
{
    pub(super) fn last(&self) -> Option<&DrawList> { self.0.as_ref().map(|(_,list)| list) }
    pub(super) fn flush_block<T,E>(&mut self,id:&str,block:DrawList,viewport:Rect,submit:impl FnOnce(&DrawList,&[Rect])->Result<T,E>)->Result<Option<T>,E> {
        let (_,last)=self.0.as_mut().expect("局部卡片更新需要已发布帧");let regions=last.replace_block(id,block,viewport);
        if regions.is_empty() {return Ok(None);}
        match submit(last,&regions) { Ok(out)=>Ok(Some(out)),Err(error)=>{self.invalidate();Err(error)} }
    }
    pub(super) fn invalidate(&mut self) { self.0 = None; }

    /// 没有变化不调用后端；失败不能作为下一次局部更新的起点。
    pub(super) fn flush<T, E>(&mut self, key: HostGeometry, list: DrawList, viewport: Rect, submit: impl FnOnce(&DrawList, Option<Rect>) -> Result<T, E>) -> Result<Option<T>, E>
    {
        self.flush_regions(key,list,viewport,|list,regions| submit(list,regions.and_then(|rs| rs.iter().copied().reduce(union_rect))))
    }

    /// 同屏多个独立功能同时更新时，保留各自的脏区，在一次合成提交内完成。
    pub(super) fn flush_regions<T,E>(&mut self,key:HostGeometry,list:DrawList,viewport:Rect,submit:impl FnOnce(&DrawList,Option<&[Rect]>)->Result<T,E>)->Result<Option<T>,E> {
        let regions=self.0.as_ref().filter(|(k,_)| *k==key).map(|(_,prev)| dirty_regions(prev,&list,viewport));
        if regions.as_ref().is_some_and(Vec::is_empty) { self.0=Some((key,list)); return Ok(None); }
        self.invalidate();
        let outcome = submit(&list, regions.as_deref())?;
        self.0 = Some((key, list));
        Ok(Some(outcome))
    }
}

#[cfg(test)]
mod tests
{
    use super::*;
    use crate::native_ui::render::{Color, DrawCommand, DpiScale, PixelRect};

    #[test]
    fn surface_frames_skip_patch_and_recover()
    {
        let mut frames = SurfaceFrames::default();
        let geometry = |dpi| HostGeometry::for_work_area(PixelRect::from_xywh(-120, 0, 100, 80), DpiScale::new(dpi));
        let viewport = Rect::new(0., 0., 100., 80.);
        let tile = Rect::new(4., 5., 12., 8.);
        let draw = |r| {
            let mut list = DrawList::new();
            list.push(DrawCommand::FillRoundRect { rect: tile, radius: 2., color: Color::rgba(r, 40, 50, 255) });
            list
        };
        let submit = |_: &DrawList, region| Ok::<_, ()>(region);
        assert_eq!(frames.flush(geometry(96), draw(10), viewport, submit), Ok(Some(None)));
        assert_eq!(frames.flush(geometry(96), draw(10), viewport, |_, _| -> Result<(), ()> { panic!("重复内容不应进入后端") }), Ok(None));
        assert!(matches!(frames.flush(geometry(96), draw(20), viewport, submit), Ok(Some(Some(_)))));
        assert_eq!(frames.flush(geometry(120), draw(20), viewport, submit), Ok(Some(None)));
        assert!(frames.flush(geometry(120), draw(30), viewport, |_, _| Err::<(), _>(())).is_err());
        assert_eq!(frames.flush(geometry(120), draw(20), viewport, submit), Ok(Some(None)));
    }
}
