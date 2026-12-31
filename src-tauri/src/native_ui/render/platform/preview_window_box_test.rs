//! 四组软件窗口内容盒：用真正的 PNG 解码和正式绘制入口，不创建 HWND 或采集用户屏幕。
use super::*;

#[test]
fn png_decode_and_draw_fit_the_same_preview_box_at_two_dpis() {
    let path=std::env::temp_dir().join(format!("preview-box-{}.png",crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    image::RgbaImage::from_fn(2048,512,|x,_|if x<1024{image::Rgba([240,20,40,255])}else{image::Rgba([10,40,220,255])}).save(&path).unwrap();
    let _com=crate::native_ui::render::host::ComApartment::enter().unwrap();
    let mut painter=Painter::new().unwrap();let palette=crate::native_ui::render::theme::resolve(&Default::default()).palette;
    let content=PreviewContent::Image(path.clone());
    assert_eq!(loading_phase(true, 0), loading_phase(true, 249), "250ms 内不换点");
    assert_ne!(loading_phase(true, 0), loading_phase(true, 250), "到 250ms 换下一个点");
    assert_eq!(loading_phase(true, 0), loading_phase(true, 750), "三个点循环");
    assert_eq!(loading_phase(false, 0), loading_phase(false, 250), "减少动效时三点不动");
    for (work,dpi,outer,cell,texture,ink) in [
        ((1920.,1080.),96,(520.,420.),(488,388),(488,122),(16.,149.,488.,122.)),
        ((1920.,1080.),144,(520.,420.),(732,582),(732,183),(16.,149.,488.,122.)),
        ((320.,200.),96,(320.,200.),(288,168),(288,72),(16.,64.,288.,72.)),
        ((320.,200.),144,(320.,200.),(432,252),(432,108),(16.,64.,288.,72.)),
    ] {
        let work=Rect::new(1200.,50.,work.0,work.1);let scale=DpiScale::new(dpi);
        // 加载态：三点居中、说明行居中，三个相位只差哪一点亮着。
        for phase in 0..3 {
            let card = loading_card(work, scale, "正在加载图片", phase);
            assert_eq!((card.width, card.height), outer, "加载卡片与预览外框同尺寸");
            let list = draw_card_at(&card, 0., &palette);
            let dots = list.commands().iter().filter_map(|cmd| match cmd { DrawCommand::FillRoundRect { rect, radius, .. } if (*radius - LOADING_DOT / 2.).abs() < 0.01 => Some(*rect), _ => None }).collect::<Vec<_>>();
            assert_eq!(dots.len(), 3, "三点都画出来");
            let content_left = PADDING;
            let content_right = card.width - PADDING;
            let left = dots[0].x;
            let right = dots.iter().map(|rect| rect.right()).fold(0., f32::max);
            assert!(((left - content_left) - (content_right - right)).abs() < 0.51, "三点组水平居中：{left} / {right}");
            assert!(list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Text { text, align: TextAlign::Center, .. } if text == "正在加载图片")), "说明行居中");
            assert_eq!(dots[1].x - dots[0].x, LOADING_DOT + LOADING_GAP, "点间距固定");
        }
        let status = image_status_card(work, scale, "图片不可用");
        assert_eq!((status.width, status.height), outer);
        assert!(draw_card_at(&status, 0., &palette).commands().iter().any(|cmd| matches!(cmd, DrawCommand::Text { text, .. } if text == "图片不可用")), "失败态仍是一行说明");
        let card=build_card_with(&content,&mut painter,work,scale,&crate::native_ui::render::ui_params::UiParams::baseline()).unwrap();let image=card.image.as_ref().unwrap();
        assert_eq!((card.width,card.height),outer);assert_eq!(preview_box(work,scale).2,cell);
        assert_eq!((image.width,image.height),texture);assert_eq!(&image.bgra[..4],&[40,20,240,255]);assert_eq!(&image.bgra[image.bgra.len()-4..],&[220,40,10,255]);
        let list=draw_card_at(&card,0.,&palette);let (rect,image)=list.commands().iter().find_map(|c|if let DrawCommand::Image{rect,image}=c{Some((rect,image))}else{None}).unwrap();
        assert_eq!((rect.x,rect.y,rect.width,rect.height),ink);assert_eq!((image.width() as i32,image.height() as i32),texture);
        assert_eq!((rect.width*scale.scale(),rect.height*scale.scale()),(texture.0 as f32,texture.1 as f32));
        eprintln!("preview_software work={}x{} dpi={} target={:?} decoded={:?} draw={:?}",work.width,work.height,dpi,cell,texture,ink);
    }
    std::fs::remove_file(path).unwrap();
}
