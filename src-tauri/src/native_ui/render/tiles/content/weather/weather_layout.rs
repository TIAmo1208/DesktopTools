//! 天气模块的 DIP 布局：同一个小时模块盒同时决定分页、绘制和命中。
use super::*;
use crate::native_ui::render::{geometry_dump::keys, text_metrics::{caption_width, wrapped_height}, ui_params::UiParams};

/// 当前天气图形边长（DIP）：与布局、文字起点同源。
const WEATHER_ICON: f32 = 28.;

/// 元素级文字尺寸：键由调用处声明，默认值与区间就地给出（P1 只接绘制尺寸，不改布局节奏）。
fn px(params: &UiParams, key: &str, base: f32, min: f32, max: f32) -> f32 { params.len(&format!("official.weather.{key}"), base, min, max) }

/// 各档只保留实际可见的模块；底栏不参与预报行高分配。
pub(super) struct Layout {
    mode: WeatherMode,
    current: Rect,
    pub(super) hourly: Option<Rect>,
    pub(super) daily: Option<Rect>,
    footer: Rect,
    pub(super) font: f32,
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
        let main=temp.max(WEATHER_ICON);
        let current_h=main+8.+line(font-1.,true);
        let hour_h=if w.hours.is_empty(){47.+line(font-1.,true)}else{39.+line((font-2.).max(11.),false)+2.*HOUR_ROW_GAP+HOUR_GLYPH+line(font,false)+if w.hourly_error.is_some(){8.+line(font-1.,true)}else{0.}};
        let bar_h=|width:f32| -> f32 { if hour_limit(width,w.hours.len(),w.font)>0.01 {10.} else {0.} };
        let natural_width=(44.+width(&w.temperature,temp)+width(&w.condition,font)).max(w.today_range.as_deref().map_or(0.,|s|width(s,font-1.)));
        let side=mode==WeatherMode::Hourly;
        let current=Rect::new(r.x,r.y,if side {natural_width.min((r.width-8.-hour_cell(font)).max(0.))} else {r.width},if side {current_h.max(hour_h)} else {current_h});
        let mut hourly=match mode {WeatherMode::Hourly=>Some(Rect::new(current.right()+8.,r.y,(r.right()-current.right()-8.).max(0.),hour_h)),WeatherMode::Full=>Some(Rect::new(r.x,current.bottom()+8.,r.width,hour_h)),_=>None};
        // 滚动条细线画在行底：预留 10 DIP 让线不压温度；可用高度不够时只补到内容盒底部，行高不越界。
        if let Some(h)=hourly.as_mut(){let add:f32=bar_h(h.width).min((r.bottom()-h.bottom()).max(0.));h.height+=add;}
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
            let mut y=current.bottom()+3.;
            let hour_block=if bar_h(r.width)>0.01 {COMPACT_BAR_RESERVE} else {0.}+line((font-2.).max(11.),false)+HOUR_ROW_GAP_COMPACT+HOUR_GLYPH+HOUR_ROW_GAP_COMPACT+line(font,false);
            if !w.hours.is_empty() && y+hour_block<=bottom {
                hourly=Some(Rect::new(r.x,y,r.width,hour_block));
                y+=hour_block+2.; // 紧凑档留出细线后仍容纳下方完整七天。
                compact=true;
            }
            // 紧凑 7 天：标题 19 + 4 + 图标 16 + 4 + 描述 16 + 2 + 范围 15；与 `paint_days_compact` 同一节奏。
            let day_block=line(font,true)+4.+16.+4.+16.+2.+line((font-2.).max(11.),false);
            if !w.days.is_empty() && y+day_block<=bottom {
                daily=Some(Rect::new(r.x,y,r.width,day_block));
                compact=true;
            }
        }
        w.last_mode.set(mode); // 自动档时菜单读这个“看得见的档位”。
        Self{mode,current,hourly,daily,footer:Rect::new(r.x,r.bottom()-18.,r.width,18.),font,compact}
    }
    pub(super) fn paint(&self,list:&mut DrawList,w:&Weather,color:Color,offset:f32,hover:Option<&str>,press:Option<&str>,params:&UiParams){
        let r=self.current;let font=self.font;
        // 文字尺寸可按元素覆盖；默认值取自调参定稿（以正文 13 DIP 为基准随字号缩放），布局节奏仍按基础档。
        let scale=font/13.;
        let temp=px(params,"summary.temp.fontSize",40.*scale,6.,64.);
        let cond=px(params,"summary.cond.fontSize",10.*scale,6.,32.);
        let detail=px(params,"summary.detail.fontSize",11.*scale,6.,32.);
        let main=temp.max(WEATHER_ICON);
        list.note_box(keys::WEATHER_CURRENT,r);
        let glyph=Rect::new(r.x,r.y+(main-28.)/2.,28.,28.);list.note_box(keys::WEATHER_CURRENT_GLYPH,glyph);weather_glyph(list,glyph,w.source,w.code.as_deref(),color);
        let t=Rect::new(r.x+36.,r.y+(main-temp)/2.,width(&w.temperature,temp),temp);
        list.push_tagged(keys::WEATHER_CURRENT_TEMPERATURE,caption(t,&w.temperature,temp,color,TextAlign::Start));
        let x=t.right()+8.;let h=line(cond,true);list.push_tagged(keys::WEATHER_CURRENT_CONDITION,caption(Rect::new(x,r.y+(main-h)/2.,width(&w.condition,cond).min((r.right()-x).max(0.)),h),&w.condition,cond,color,TextAlign::Start));
        let r2=Rect::new(r.x,r.y+main+8.,r.width,line(detail,true));
        if let Some(range)=&w.today_range {list.push_tagged(keys::WEATHER_CURRENT_RANGE,caption(r2,range,detail,color,TextAlign::Start));} else {list.push(caption(r2,if w.condition=="正在获取天气" {"正在获取"}else{"暂不可用"},detail,color,TextAlign::Start));}
        if let Some(r)=self.hourly {self.paint_hours(list,r,w,color,offset,hover,press,params);}
        if let Some(r)=self.daily {if self.compact {self.paint_days_compact(list,r,w,color,params);} else {self.paint_days(list,r,w,color,params);}}
        if let Some(text)=&w.footer {
            let r=self.footer;let size=px(params,"summary.detail.fontSize",11.*scale,6.,32.);list.note_text_style("weather.footer",size,400,color);list.push_tagged("weather.footer",DrawCommand::PushClip{rect:r});rule(list,r,color);
            let failure=w.failure.as_deref().unwrap_or("");let natural=width(text,size);let error_w=width(failure,size);let space=(r.width-if failure.is_empty(){0.}else{8.}).max(0.);let shrink=(space/(natural+error_w).max(1.)).min(1.);let left=natural*shrink;let h=line(size,true);
            list.push(caption(Rect::new(r.x,r.y+3.,left,h),text,size,color,TextAlign::Start));if !failure.is_empty(){list.push(caption(Rect::new(r.x+left+8.,r.y+3.,space-left,h),failure,size,Color(0xdf3939ff),TextAlign::Start));}
            list.push(DrawCommand::PopClip);
        }
    }
    /// 摘要档的横向 7 天：与完整档同一列网格，去掉标题、描述限一行，模块高度因此是确定的。
    fn paint_days_compact(&self,list:&mut DrawList,r:Rect,w:&Weather,color:Color,params:&UiParams){
        let font=self.font;let hh=line(font,true);let small=font*0.8333;
        let label_size=px(params,"daily.date.fontSize",font,6.,32.);let icon=px(params,"daily.iconSize",16.,8.,48.);let range_size=px(params,"daily.tempFontSize",(font-2.).max(11.),6.,32.);
        let cw=((r.width-48.)/7.).max(1.);
        list.note_box(keys::WEATHER_DAILY,r);
        for (i,day) in w.days.iter().take(7).enumerate(){
            let label=if day.is_today{"今天"}else{&day.weekday};
            let x=r.x+i as f32*(cw+8.);
            list.note_box(keys::WEATHER_DAY,Rect::new(x,r.y,cw,r.height));
            list.push(caption(Rect::new(x,r.y,cw,line(label_size,true)),label,label_size,color,TextAlign::Center));
            weather_glyph(list,Rect::new(x+(cw-icon)/2.,r.y+hh+4.,icon,icon),w.source,day.code.as_deref(),color);
            list.push(DrawCommand::Text{rect:Rect::new(x,r.y+hh+4.+16.+4.,cw,16.),text:day.description.clone(),size:small,weight:400,color,align:TextAlign::Center,max_lines:1});
            list.push(caption(Rect::new(x,r.y+hh+4.+16.+4.+16.+2.,cw,line(range_size,false)),&day.range,range_size,color,TextAlign::Center));
        }
    }

    fn paint_hours(&self,list:&mut DrawList,r:Rect,w:&Weather,color:Color,offset:f32,hover:Option<&str>,press:Option<&str>,params:&UiParams){
        let font=self.font;
        let size=px(params,"hourly.time.fontSize",(font-2.).max(11.),6.,32.);
        let temp_size=px(params,"hourly.temp.fontSize",10.*(font/13.),6.,32.);
        let bar_height=px(params,"hourly.scrollbar.height",3.,1.,12.);
        let bar_radius=px(params,"hourly.scrollbar.thumbRadius",8.,0.,8.);
        let track_alpha=px(params,"hourly.scrollbar.trackAlpha",0.,0.,1.);
        let time_h=line(size,false);
        list.note_box(keys::WEATHER_HOURLY,r);
        if !self.compact {rule(list,r,color); let h=line(font,true);list.push_tagged(keys::WEATHER_HOURLY_TITLE,caption(Rect::new(r.x,r.y+7.+(24.-h)/2.,r.width,h),"小时预报",font,color,TextAlign::Start));}
        let stride=hour_stride(r.width,w.hours.len(),w.font); let cw=(stride-HOUR_CELL_GAP).max(0.);
        let offset=offset.clamp(0.,hour_limit(r.width,w.hours.len(),w.font));
        let (y,gap)=if self.compact {(r.y,HOUR_ROW_GAP_COMPACT)}else{(r.y+39.,HOUR_ROW_GAP)};
        list.push(DrawCommand::PushClip{rect:r});
        for (i,hour) in w.hours.iter().enumerate(){let x=r.x+i as f32*stride-offset;
            if x+cw<=r.x || x>=r.right(){continue;}
            list.begin_group(keys::WEATHER_HOUR);list.push(caption(Rect::new(x,y,cw,time_h),&hour.time,size,color,TextAlign::Center));weather_glyph(list,Rect::new(x+(cw-HOUR_GLYPH)/2.,y+time_h+gap,HOUR_GLYPH,HOUR_GLYPH),w.source,hour.code.as_deref(),color);list.push(caption(Rect::new(x,y+time_h+HOUR_GLYPH+2.*gap,cw,line(temp_size,false)),&hour.temperature,temp_size,color,TextAlign::Center));list.end_group();}
        list.push(DrawCommand::PopClip);
        let bar=self.bar(w.hours.len(),offset);
        if w.hours.is_empty()||w.hourly_error.is_some(){let h=line(font-1.,true);list.push(caption(Rect::new(r.x,r.bottom()-h-if bar.is_some(){10.}else{0.},r.width,h),w.hourly_error.as_deref().unwrap_or(if w.failure.is_some(){"暂不可用"}else if w.condition=="正在获取天气"{"正在获取"}else{"小时预报暂不可用"}),font-1.,color,TextAlign::Start));}
        if let Some((track,thumb))=bar {
            for (key,rect,alpha) in [(keys::WEATHER_HOURLY_TRACK,track,track_alpha),(keys::WEATHER_HOURLY_THUMB,thumb,if press==Some("weather-scrollbar"){0.75}else if hover==Some("weather-scrollbar"){0.60}else{0.45})] {list.push_tagged(key,DrawCommand::FillRoundRect{rect:Rect::new(rect.x,rect.bottom()-6.,rect.width,bar_height),radius:bar_radius,color:color.with_alpha(alpha)});}
        }
    }
    fn paint_days(&self,list:&mut DrawList,r:Rect,w:&Weather,color:Color,params:&UiParams){
        let font=self.font;let hh=line(font,true);let top=r.y+7.+hh+8.;let horizontal=self.mode==WeatherMode::Full;let cw=(r.width-48.)/7.;let small=font*0.8333;
        let label_size=px(params,"daily.date.fontSize",font,6.,32.);let icon=px(params,"daily.iconSize",16.,8.,48.);let range_size=px(params,"daily.tempFontSize",(font-1.).max(8.),6.,32.);
        list.note_box(keys::WEATHER_DAILY,r);rule(list,r,color);list.push_tagged(keys::WEATHER_DAILY_TITLE,caption(Rect::new(r.x,r.y+7.,r.width,hh),"7 天预报",font,color,TextAlign::Start));
        let description_h=w.days.iter().take(7).map(|d|wrapped_height(&d.description,small,400,cw).ceil().max(16.)).fold(0.,f32::max);
        for (i,day) in w.days.iter().take(7).enumerate(){let label=if day.is_today{"今天"}else{&day.weekday};
            if horizontal {let x=r.x+i as f32*(cw+8.);let y=top+hh+28.;let dh=hh+34.+description_h+line((font-2.).max(11.),false);list.note_box(keys::WEATHER_DAY,Rect::new(x,top,cw,dh));list.push(caption(Rect::new(x,top,cw,line(label_size,true)),label,label_size,color,TextAlign::Center));weather_glyph(list,Rect::new(x+(cw-icon)/2.,top+hh+6.,icon,icon),w.source,day.code.as_deref(),color);list.push(DrawCommand::Text{rect:Rect::new(x,y,cw,description_h),text:day.description.clone(),size:small,weight:400,color,align:TextAlign::Center,max_lines:0});list.push(caption(Rect::new(x,y+description_h+6.,cw,line(range_size,false)),&day.range,range_size,color,TextAlign::Center));}
            else {let y=top+i as f32*27.;let rw=width(&day.range,range_size);list.note_box(keys::WEATHER_DAY,Rect::new(r.x,y,r.width,22.));list.push(caption(Rect::new(r.x,y,42.,22.),label,label_size,color,TextAlign::Start));weather_glyph(list,Rect::new(r.x+48.,y+3.,icon,icon),w.source,day.code.as_deref(),color);list.push(caption(Rect::new(r.x+72.,y,(r.width-78.-rw).max(0.),22.),&day.description,small,color,TextAlign::Start));list.push(caption(Rect::new(r.right()-rw,y,rw,22.),&day.range,range_size,color,TextAlign::End));}
        }
        if w.days.is_empty()||w.daily_error.is_some(){let h=line(font-1.,true);list.push(caption(Rect::new(r.x,r.bottom()-h,r.width,h),w.daily_error.as_deref().unwrap_or(if w.failure.is_some(){"暂不可用"}else if w.condition=="正在获取天气"{"正在获取"}else{"日预报暂不可用"}),font-1.,color,TextAlign::Start));}
    }
}
