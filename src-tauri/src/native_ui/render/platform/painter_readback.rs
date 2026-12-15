//! 仅在所属绘制线程、两次提交之间使用。把已经发布的指令重放到同设备的小位图，不采屏。
use super::*;
impl Painter {
    /// 从已发布的行裁出可见像素，保留物理像素抓取点；不读取屏幕或文件。
    pub(in crate::native_ui::render) fn drag_row_pixels(&mut self, devices: &crate::native_ui::render::host::Devices, list: &DrawList, visible: Rect, press: (f32,f32), dpi: DpiScale) -> Option<(crate::native_ui::render::draw::ImageRef,(i32,i32))> {
        if !visible.contains(press.0,press.1) { return None; }
        let scale=dpi.scale(); let (x,y)=((visible.x*scale).floor(),(visible.y*scale).floor());
        let (w,h)=(((visible.right()*scale).ceil()-x) as u32,((visible.bottom()*scale).ceil()-y) as u32);
        if w==0 || h==0 || u64::from(w)*u64::from(h)>1024*1024 { return None; }
        let mut clipped=DrawList::new(); clipped.push(DrawCommand::PushClip{rect:visible}); clipped.append(&list.patch(visible)); clipped.push(DrawCommand::PopClip);
        let bgra=self.read_bgra(devices,&clipped.translated(-x/scale,-y/scale),dpi,w,h).ok()?;
        let grab=(((press.0*scale).round()-x).clamp(0.,(w-1) as f32) as i32,((press.1*scale).round()-y).clamp(0.,(h-1) as f32) as i32);
        Some((crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage{width:w as i32,height:h as i32,bgra,data_url:String::new()})),grab))
    }
    pub(in crate::native_ui::render) fn read_bgra(&mut self,devices:&crate::native_ui::render::host::Devices,list:&DrawList,dpi:DpiScale,width:u32,height:u32)->Result<Vec<u8>> {
        if width==0 || height==0 || u64::from(width)*u64::from(height)>33_554_432 {return Err(Error::new(E_FAIL,"离屏位图尺寸超限"));}
        let ctx=&devices.context;let size=D2D_SIZE_U{width,height};
        let mut props=D2D1_BITMAP_PROPERTIES1{pixelFormat:D2D1_PIXEL_FORMAT{format:DXGI_FORMAT_B8G8R8A8_UNORM,alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED},dpiX:dpi.dpi as f32,dpiY:dpi.dpi as f32,bitmapOptions:D2D1_BITMAP_OPTIONS_TARGET,..Default::default()};
        unsafe {
            let target=ctx.CreateBitmap(size,None,0,&props)?;
            ctx.SetTarget(&target);ctx.BeginDraw();ctx.Clear(None);
            let painted=self.paint(ctx,list,dpi,None);let ended=ctx.EndDraw(None,None);ctx.SetTarget(None);painted?;ended?;
            props.bitmapOptions=D2D1_BITMAP_OPTIONS_CPU_READ|D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let staging=ctx.CreateBitmap(size,None,0,&props)?;staging.CopyFromBitmap(None,&target,None)?;
            let row=width as usize*4;let mut out=Vec::with_capacity(row*height as usize);
            let mapped=staging.Map(D2D1_MAP_OPTIONS_READ)?;
            for y in 0..height as usize {out.extend_from_slice(std::slice::from_raw_parts(mapped.bits.add(y*mapped.pitch as usize),row));}
            staging.Unmap()?;Ok(out)
        }
    }
}
