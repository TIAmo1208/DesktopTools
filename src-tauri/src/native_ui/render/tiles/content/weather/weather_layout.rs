//! 天气模块的 DIP 布局：同一个小时模块盒同时决定分页、绘制和命中。
use super::*;
use crate::native_ui::render::{geometry_dump::keys, text_metrics::{caption_width, wrapped_height}};

/// 各档只保留实际可见的模块；底栏不参与预报行高分配。
pub(super) struct Layout {
    mode: WeatherMode,
    current: Rect,
    pub(super) hourly: Option<Rect>,
    pub(super) daily: Option<Rect>,
    footer: Rect,
    font: f32,
    /// 摘要档的紧凑模块：没有标题与翻页按钮，命中也不提供小时翻页。
    pub(super) compact: bool,
}
fn line(size:f32, cjk:bool)->f32 { (size * if cjk {1.44} else {1.32}).round() }
fn width(text:&str,size:f32)->f32 { caption_width(text,size,400) }
fn caption(rect:Rect,text:&str,size:f32,color:Color,align:TextAlign)->DrawCommand { DrawCommand::Caption {rect,text:text.into(),size,weight:400,color,align} }
fn rule(list:&mut DrawList,r:Rect,color:Color) {list.push(DrawCommand::FillRoundRect{rect:Rect::new(r.x,r.y,r.width,1.),radius:0.,color});}
impl Layout {
    pub(super) fn new(r:Rect,w:&Weather)->Self {
        let font=w.font;
        let mode=w.fixed.unwrap_or_else(||weather_mode(r.width*13./font,r.height*13./font));
        let temp=font*if mode==WeatherMode::Summary {2.}else{2.46};
        let main=temp.max(28.);
        let current_h=main+8.+line(font-1.,true);
        let hour_h=if w.hours.is_empty(){47.+line(font-1.,true)}else{39.+line((font-2.).max(11.),false)+28.+line(font,false)+if w.hourly_error.is_some(){8.+line(font-1.,true)}else{0.}};
        let natural_width=(44.+width(&w.temperature,temp)+width(&w.condition,font)).max(w.today_range.as_deref().map_or(0.,|s|width(s,font-1.)));
        let side=mode==WeatherMode::Hourly;
        let current=Rect::new(r.x,r.y,if side {natural_width.min((r.width-8.-56.).max(0.))} else {r.width},if side {current_h.max(hour_h)} else {current_h});
        let mut hourly=match mode {WeatherMode::Hourly=>Some(Rect::new(current.right()+8.,r.y,(r.right()-current.right()-8.).max(0.),hour_h)),WeatherMode::Full=>Some(Rect::new(r.x,current.bottom()+8.,r.width,hour_h)),_=>None};
        let count=w.days.len().min(7);
        let day_h=if count==0{8.+line(font-1.,true)}else if mode==WeatherMode::Full {let col=((r.width-48.)/7.).max(1.); line(font,true)+34.+w.days.iter().take(7).map(|d|wrapped_height(&d.description,font*0.8333,400,col).ceil().max(16.)).fold(0.,f32::max)+line((font-2.).max(11.),false)}else{22.*count as f32+5.*count.saturating_sub(1) as f32};
        let mut daily=matches!(mode,WeatherMode::Full|WeatherMode::Daily).then(||Rect::new(r.x,hourly.unwrap_or(current).bottom()+8.,r.width,7.+line(font,true)+8.+day_h+if count>0 && w.daily_error.is_some(){8.+line(font-1.,true)}else{0.}));
        // 摘要档按实机反馈补出紧凑模块：默认 360×280 建出的格子内容区只有 336×228，
        // 按完整档门槛永远停在当前天气，用户看不到逐小时与 7 天。这里沿用同一套行/列节奏，
        // 只去掉模块标题和翻页按钮，放不下就不画（不压缩到不可读）。
        // 只有自动选档才补紧凑预报；显式固定「摘要」必须只显示摘要（用户选的就是这一档）。
        let mut compact=false;
        if mode==WeatherMode::Summary && w.fixed.is_none() {
            let bottom=r.bottom()-18.;
            let mut y=current.bottom()+6.;
            let hour_block=line((font-2.).max(11.),false)+4.+16.+4.+line(font,false);
            if !w.hours.is_empty() && y+hour_block<=bottom {
                hourly=Some(Rect::new(r.x,y,r.width,hour_block));
                y+=hour_block+6.;
                compact=true;
            }
            let day_block=line(font,true)+6.+16.+6.+16.+4.+line((font-2.).max(11.),false);
            if !w.days.is_empty() && y+day_block<=bottom {
                daily=Some(Rect::new(r.x,y,r.width,day_block));
                compact=true;
            }
        }
        w.last_mode.set(mode); // 自动档时菜单读这个“看得见的档位”。
        Self{mode,current,hourly,daily,footer:Rect::new(r.x,r.bottom()-18.,r.width,18.),font,compact}
    }
    pub(super) fn paint(&self,list:&mut DrawList,w:&Weather,color:Color,page:usize,hover:Option<&str>,press:Option<&str>){
        let r=self.current;let font=self.font;let temp=font*if self.mode==WeatherMode::Summary {2.}else{2.46};let main=temp.max(28.);
        list.note_box(keys::WEATHER_CURRENT,r);
        let glyph=Rect::new(r.x,r.y+(main-28.)/2.,28.,28.);list.note_box(keys::WEATHER_CURRENT_GLYPH,glyph);weather_glyph(list,glyph,w.source,w.code.as_deref(),color);
        let t=Rect::new(r.x+36.,r.y+(main-temp)/2.,width(&w.temperature,temp),temp);
        list.push_tagged(keys::WEATHER_CURRENT_TEMPERATURE,caption(t,&w.temperature,temp,color,TextAlign::Start));
        let x=t.right()+8.;let h=line(font,true);list.push_tagged(keys::WEATHER_CURRENT_CONDITION,caption(Rect::new(x,r.y+(main-h)/2.,width(&w.condition,font).min((r.right()-x).max(0.)),h),&w.condition,font,color,TextAlign::Start));
        let r2=Rect::new(r.x,r.y+main+8.,r.width,line(font-1.,true));
        if let Some(range)=&w.today_range {list.push_tagged(keys::WEATHER_CURRENT_RANGE,caption(r2,range,font-1.,color,TextAlign::Start));} else {list.push(caption(r2,if w.condition=="正在获取天气" {"正在获取"}else{"暂不可用"},font-1.,color,TextAlign::Start));}
        if let Some(r)=self.hourly {if self.compact {self.paint_hours_compact(list,r,w,color);} else {self.paint_hours(list,r,w,color,page,hover,press);}}
        if let Some(r)=self.daily {if self.compact {self.paint_days_compact(list,r,w,color);} else {self.paint_days(list,r,w,color);}}
        if let Some(text)=&w.footer {
            let r=self.footer;list.note_text_style("weather.footer",font,400,color);list.push_tagged("weather.footer",DrawCommand::PushClip{rect:r});rule(list,r,color);
            let size=(font-2.).max(11.);let failure=w.failure.as_deref().unwrap_or("");let natural=width(text,size);let error_w=width(failure,size);let space=(r.width-if failure.is_empty(){0.}else{8.}).max(0.);let shrink=(space/(natural+error_w).max(1.)).min(1.);let left=natural*shrink;let h=line(size,true);
            list.push(caption(Rect::new(r.x,r.y+3.,left,h),text,size,color,TextAlign::Start));if !failure.is_empty(){list.push(caption(Rect::new(r.x+left+8.,r.y+3.,space-left,h),failure,size,Color(0xdf3939ff),TextAlign::Start));}
            list.push(DrawCommand::PopClip);
        }
    }
    /// 摘要档的紧凑小时条：单行、无标题与翻页，只画放得下的前若干小时（时间 / 图形 / 温度）。
    fn paint_hours_compact(&self,list:&mut DrawList,r:Rect,w:&Weather,color:Color){
        let font=self.font;let size=(font-2.).max(11.);let time_h=line(size,false);let (n,_)=hourly_paging(r.width,w.hours.len());
        list.note_box(keys::WEATHER_HOURLY,r);
        let cw=((r.width-8.*(n-1) as f32)/n as f32).max(0.);
        for (i,hour) in w.hours.iter().take(n).enumerate(){
            let x=r.x+i as f32*(cw+8.);
            list.begin_group(keys::WEATHER_HOUR);
            list.push(caption(Rect::new(x,r.y,cw,time_h),&hour.time,size,color,TextAlign::Center));
            weather_glyph(list,Rect::new(x+(cw-16.)/2.,r.y+time_h+4.,16.,16.),w.source,hour.code.as_deref(),color);
            list.push(caption(Rect::new(x,r.y+time_h+4.+16.+4.,cw,line(font,false)),&hour.temperature,font,color,TextAlign::Center));
            list.end_group();
        }
    }

    /// 摘要档的横向 7 天：与完整档同一列网格，去掉标题、描述限一行，模块高度因此是确定的。
    fn paint_days_compact(&self,list:&mut DrawList,r:Rect,w:&Weather,color:Color){
        let font=self.font;let hh=line(font,true);let small=font*0.8333;let size=(font-2.).max(11.);
        let cw=((r.width-48.)/7.).max(1.);
        list.note_box(keys::WEATHER_DAILY,r);
        for (i,day) in w.days.iter().take(7).enumerate(){
            let label=if day.is_today{"今天"}else{&day.weekday};
            let x=r.x+i as f32*(cw+8.);
            list.note_box(keys::WEATHER_DAY,Rect::new(x,r.y,cw,r.height));
            list.push(caption(Rect::new(x,r.y,cw,hh),label,font,color,TextAlign::Center));
            weather_glyph(list,Rect::new(x+(cw-16.)/2.,r.y+hh+6.,16.,16.),w.source,day.code.as_deref(),color);
            list.push(DrawCommand::Text{rect:Rect::new(x,r.y+hh+6.+16.+6.,cw,16.),text:day.description.clone(),size:small,weight:400,color,align:TextAlign::Center,max_lines:1});
            list.push(caption(Rect::new(x,r.y+hh+6.+16.+6.+16.+4.,cw,line(size,false)),&day.range,size,color,TextAlign::Center));
        }
    }

    fn paint_hours(&self,list:&mut DrawList,r:Rect,w:&Weather,color:Color,page:usize,hover:Option<&str>,press:Option<&str>){
        let font=self.font;let (n,pages)=hourly_paging(r.width,w.hours.len());let (prev,next)=weather_hourly_buttons(r);
        list.note_box(keys::WEATHER_HOURLY,r);rule(list,r,color);
        let h=line(font,true);list.push_tagged(keys::WEATHER_HOURLY_TITLE,caption(Rect::new(r.x,r.y+7.+(24.-h)/2.,width("小时预报",font),h),"小时预报",font,color,TextAlign::Start));
        for (rect,label,key,control,disabled) in [(prev,"‹",keys::WEATHER_HOURLY_PREV,"page-prev",page==0),(next,"›",keys::WEATHER_HOURLY_NEXT,"page-next",page+1>=pages)]{
            if disabled {list.push(DrawCommand::PushOpacity{opacity:0.48});} else if press==Some(control)||hover==Some(control){list.push(DrawCommand::FillRoundRect{rect,radius:4.,color:color.with_alpha(if press==Some(control){0.20}else{0.12})});}
            list.push_tagged(key,caption(rect,label,20.,color,TextAlign::Center));if disabled {list.push(DrawCommand::PopOpacity);}
        }
        let cw=((r.width-8.*(n-1) as f32)/n as f32).max(0.);let size=(font-2.).max(11.);let time_h=line(size,false);let temp_h=line(font,false);
        for (i,hour) in w.hours.iter().skip(page*n).take(n).enumerate(){let x=r.x+i as f32*(cw+8.);let y=r.y+39.;list.begin_group(keys::WEATHER_HOUR);list.push(caption(Rect::new(x,y,cw,time_h),&hour.time,size,color,TextAlign::Center));weather_glyph(list,Rect::new(x+(cw-16.)/2.,y+time_h+6.,16.,16.),w.source,hour.code.as_deref(),color);list.push(caption(Rect::new(x,y+time_h+28.,cw,temp_h),&hour.temperature,font,color,TextAlign::Center));list.end_group();}
        if w.hours.is_empty()||w.hourly_error.is_some(){let h=line(font-1.,true);list.push(caption(Rect::new(r.x,r.bottom()-h,r.width,h),w.hourly_error.as_deref().unwrap_or(if w.failure.is_some(){"暂不可用"}else if w.condition=="正在获取天气"{"正在获取"}else{"小时预报暂不可用"}),font-1.,color,TextAlign::Start));}
    }
    fn paint_days(&self,list:&mut DrawList,r:Rect,w:&Weather,color:Color){
        let font=self.font;let hh=line(font,true);let top=r.y+7.+hh+8.;let horizontal=self.mode==WeatherMode::Full;let cw=(r.width-48.)/7.;let small=font*0.8333;
        list.note_box(keys::WEATHER_DAILY,r);rule(list,r,color);list.push_tagged(keys::WEATHER_DAILY_TITLE,caption(Rect::new(r.x,r.y+7.,r.width,hh),"7 天预报",font,color,TextAlign::Start));
        let description_h=w.days.iter().take(7).map(|d|wrapped_height(&d.description,small,400,cw).ceil().max(16.)).fold(0.,f32::max);
        for (i,day) in w.days.iter().take(7).enumerate(){let label=if day.is_today{"今天"}else{&day.weekday};
            if horizontal {let x=r.x+i as f32*(cw+8.);let y=top+hh+28.;let dh=hh+34.+description_h+line((font-2.).max(11.),false);list.note_box(keys::WEATHER_DAY,Rect::new(x,top,cw,dh));list.push(caption(Rect::new(x,top,cw,hh),label,font,color,TextAlign::Center));weather_glyph(list,Rect::new(x+(cw-16.)/2.,top+hh+6.,16.,16.),w.source,day.code.as_deref(),color);list.push(DrawCommand::Text{rect:Rect::new(x,y,cw,description_h),text:day.description.clone(),size:small,weight:400,color,align:TextAlign::Center,max_lines:0});let size=(font-2.).max(11.);list.push(caption(Rect::new(x,y+description_h+6.,cw,line(size,false)),&day.range,size,color,TextAlign::Center));}
            else {let y=top+i as f32*27.;let rw=width(&day.range,font-1.);list.note_box(keys::WEATHER_DAY,Rect::new(r.x,y,r.width,22.));list.push(caption(Rect::new(r.x,y,42.,22.),label,font,color,TextAlign::Start));weather_glyph(list,Rect::new(r.x+48.,y+3.,16.,16.),w.source,day.code.as_deref(),color);list.push(caption(Rect::new(r.x+72.,y,(r.width-78.-rw).max(0.),22.),&day.description,small,color,TextAlign::Start));list.push(caption(Rect::new(r.right()-rw,y,rw,22.),&day.range,font-1.,color,TextAlign::End));}
        }
        if w.days.is_empty()||w.daily_error.is_some(){let h=line(font-1.,true);list.push(caption(Rect::new(r.x,r.bottom()-h,r.width,h),w.daily_error.as_deref().unwrap_or(if w.failure.is_some(){"暂不可用"}else if w.condition=="正在获取天气"{"正在获取"}else{"日预报暂不可用"}),font-1.,color,TextAlign::Start));}
    }
}
