//! 仅在所属绘制线程、两次提交之间使用。把已经发布的指令重放到同设备的小位图，不采屏。
use super::*;
impl Painter {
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
