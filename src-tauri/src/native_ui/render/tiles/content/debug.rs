//! 原生测试格：只画实际宿主与快照事实，通知入口与命中共用按钮布局。
use super::*;
use crate::backend::features::notifications::ToastRequest;

// 控件名、按钮标签；最后两项不是单条通知。
const ACTIONS: [(&str,&str);7] = [("debug-toast-info","信息 1s"),("debug-toast-success","成功 5s"),("debug-toast-warning","警告 2s"),("debug-toast-error","错误 8s"),("debug-toast-loading","Loading 12s"),("debug-toast-all","连续发送 5 条"),("debug-exit","退出应用")];

pub(in crate::native_ui::render) fn debug_notifications(control:&str)->Vec<ToastRequest> {
    [("info","信息测试：显示 1 秒。",1000),("success","成功测试：显示 5 秒。",5000),("warning","警告测试：显示 2 秒。",2000),("error","错误测试：显示 8 秒。",8000),("info","加载测试：显示 12 秒。",12000)].into_iter().enumerate().filter(|(i,_)|control==ACTIONS[*i].0 || control=="debug-toast-all").map(|(i,(kind,text,ms))|ToastRequest{r#type:kind.into(),content:text.into(),source:"toast-test".into(),dedupe_key:None,loading:Some(i==4),duration_ms:ms,progress:None}).collect()
}

impl Content {
    // 七枚按钮按宽度换行；所有坐标为 DIP，绘制、滚动上限和命中均由这份矩形推导。
    fn debug_buttons(&self,id:&str,area:Rect,details:bool)->([Rect;7],f32) {
        let columns=((area.width+6.)/100.).floor().clamp(1.,7.) as usize;
        let width=((area.width+6.)/columns as f32-6.).max(0.);
        let start=if details {100.} else {20.};
        let max=(start+8.+((ACTIONS.len()-1)/columns) as f32*38.+32.-area.height).max(0.);
        let offset=self.scrolls.borrow().get(id).copied().unwrap_or(0.).clamp(0.,max);
        (std::array::from_fn(|i|Rect::new(area.x+(i%columns) as f32*(width+6.),area.y+start+8.+(i/columns) as f32*38.-offset,width,32.)),max)
    }
    pub(in crate::native_ui::render) fn scroll_debug(&self,id:&str,area:Rect,details:bool,delta:f32)->bool {
        let (_,max)=self.debug_buttons(id,area,details);
        let old=self.scrolls.borrow().get(id).copied().unwrap_or(0.).clamp(0.,max);let next=(old+delta).clamp(0.,max);
        if old==next{return false;} self.scrolls.borrow_mut().insert(id.into(),next);self.bump_instance(id);true
    }
    pub(in crate::native_ui::render) fn debug_control_at(&self,id:&str,area:Rect,details:bool,point:(f32,f32))->Option<String> {
        if !area.contains(point.0,point.1){return None;} self.debug_buttons(id,area,details).0.into_iter().position(|r|r.contains(point.0,point.1)).map(|i|ACTIONS[i].0.into())
    }
    pub(in crate::native_ui::render) fn draw_debug_host(&self,list:&mut DrawList,area:Rect,id:&str,color:Color,monitor:&str,dpi:u32,details:bool) {
        let (buttons,max)=self.debug_buttons(id,area,details);let offset=self.scrolls.borrow().get(id).copied().unwrap_or(0.).clamp(0.,max);
        let (hover,press)=self.hover_press(id);
        list.push(DrawCommand::PushClip{rect:area});
        let rows=[("宿主","原生 Direct2D".into()),("显示设备",format!("{monitor} · DPI {dpi}")),("未归类项目",format!("{} 个",self.debug.1)),("围栏",format!("{} 个 · 布局修订 {}",self.debug.2,self.debug.0)),("组件",format!("{} 个",self.debug.3))];
        for (i,(label,value)) in rows.into_iter().take(if details{5}else{1}).enumerate(){let y=area.y+i as f32*20.-offset;
            for (rect,text) in [(Rect::new(area.x,y,64.,18.),label.to_string()),(Rect::new(area.x+68.,y,(area.width-68.).max(0.),18.),value)]{list.push(DrawCommand::Caption{rect,text,size:12.,weight:400,color,align:TextAlign::Start});}
        }
        for ((key,label),rect) in ACTIONS.into_iter().zip(buttons) {
            if press.as_deref()==Some(key)||hover.as_deref()==Some(key){list.push(DrawCommand::FillRoundRect{rect,radius:4.,color:color.with_alpha(0.15)});}
            list.push(DrawCommand::StrokeRoundRect{rect,radius:4.,width:1.,color:color.with_alpha(0.4)});
            list.push(DrawCommand::Caption{rect,text:label.into(),size:12.,weight:400,color,align:TextAlign::Center});
        }
        list.push(DrawCommand::PopClip);
    }
}
