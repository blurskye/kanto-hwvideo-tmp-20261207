//! Source-anchored media inspection. Presentation never mutates the draft.
use super::*;
use crate::primitives::motion::{Rect, Zoom};
use std::{rc::Rc, time::Duration};

#[derive(Clone, PartialEq)]
pub(super) struct Request {
    pub target: Target,
    pub file: StoredAttachment,
    pub image: Option<Rc<selection::Image>>,
    pub video: Option<super::video::Local>,
    pub upload_key: Option<u64>,
    pub return_to: String,
}
pub(super) fn close(mut app: Signal<AppState>) {
    if app.peek().attachment_state.viewing.is_some() {
        app.write().attachment_state.view_closing = true;
    }
}
fn finish(mut app: Signal<AppState>, key: &str) {
    if !app.peek().attachment_state.view_closing
        || !app
            .peek()
            .attachment_state
            .viewing
            .as_ref()
            .is_some_and(|r| r.return_to == key)
    {
        return;
    }
    app.write().attachment_state.viewing = None;
    crate::primitives::focus::current().request(key);
}
#[component]
pub(crate) fn ImagePreviewHost(mut app: Signal<AppState>) -> Element {
    super::library::use_prefetch(app);
    use_effect(move || {
        if app
            .read()
            .attachment_state
            .viewing
            .as_ref()
            .is_some_and(|v| !v.target.current(&app.read()))
        {
            app.write().attachment_state.viewing = None;
        }
    });
    let state = app.read();
    let request = state
        .attachment_state
        .viewing
        .clone()
        .filter(|v| v.target.current(&state));
    rsx! { if let Some(request)=request { ImagePreview { key:"{request.return_to}",app,request,closing:state.attachment_state.view_closing } } }
}

#[component]
fn ImagePreview(app: Signal<AppState>, request: Request, closing: bool) -> Element {
    let mut zoom = use_signal(Zoom::default);
    let mut area = use_signal(|| None::<Rect>);
    let mut aspect = use_signal(|| None::<f64>);
    let mut image_failed = use_signal(|| false);
    let mut origin = use_signal(|| None::<Rect>);
    let mut shown = use_signal(|| false);
    let mut started = use_signal(|| false);
    let mut playing = use_signal(|| false);
    let mut image_node = use_signal(|| None::<MountedEvent>);
    let mut stage_node = use_signal(|| None::<MountedEvent>);
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    let source = run_view::capture(app);
    let target = request.target.clone();
    let video_file = app
        .read()
        .attachment_state
        .previews
        .iter()
        .find(|p| p.target == target && Some(p.key) == request.upload_key)
        .map(|p| p.file.clone())
        .unwrap_or_else(|| request.file.clone());
    let id = (!video_file.id.is_empty()).then(|| video_file.id.clone());
    let original = request
        .image
        .as_ref()
        .is_some_and(|i| i.0.starts_with("blob:"))
        && !request.file.is_video();
    let expanded = use_resource(use_reactive!(|id, target, original| {
        let source = source.clone();
        async move {
            if original {
                return None;
            }
            let id = id?;
            let preview = source
                .connection
                .endpoint
                .as_ref()
                .ok()?
                .attachment_preview(target.directory(&app.peek())?, id.clone(), true)
                .await
                .ok()?;
            if !source.authority_current() || !target.current(&app.peek()) || preview.id != id {
                return None;
            }
            let png = preview.png_base64?;
            if png.len() > ATTACHMENT_EXPANDED_PREVIEW_BYTES {
                return None;
            }
            Some(selection::Image::data(
                "image/png",
                &STANDARD.decode(png).ok()?,
            ))
        }
    }));
    let image = expanded
        .read()
        .as_ref()
        .and_then(Clone::clone)
        .or_else(|| request.image.clone());
    let is_video = request.file.is_video();
    let image_ready = image.is_some() && !image_failed();
    let measure_image = use_callback(move |()| {
        spawn(async move {
            if let Some(node) = image_node() {
                if let Ok(r) = node.get_client_rect().await {
                    if r.size.width > 0.0 && r.size.height > 0.0 {
                        aspect.set(Some(r.size.width / r.size.height));
                    }
                }
            }
        });
    });
    let resolved = original || expanded.read().is_some();
    let ready = area().is_some()
        && (aspect().is_some() || is_video || image_failed() || (!image_ready && resolved));
    let key = request.return_to.clone();
    use_resource(use_reactive!(|closing, ready, reduced, key| async move {
        if !ready && !closing {
            return;
        }
        origin.set(crate::primitives::focus::current().rect(&key).await);
        if closing {
            zoom.write().cancel();
            zoom.write().fit();
            shown.set(false);
            if !reduced {
                futures_timer::Delay::new(Duration::from_millis(260)).await;
            }
            finish(app, &key);
        } else {
            // Mount only after source geometry is known. CSS starting-style
            // supplies the first frame; a timer cannot guarantee a browser paint.
            started.set(true);
            shown.set(true);
            if !reduced {
                futures_timer::Delay::new(Duration::from_millis(260)).await;
            }
            playing.set(true);
        }
    }));
    let measure = use_callback(move |()| {
        spawn(async move {
            if let Some(node) = stage_node() {
                if let Ok(r) = node.get_client_rect().await {
                    let r = Rect {
                        x: r.origin.x,
                        y: r.origin.y,
                        w: r.size.width,
                        h: r.size.height,
                    };
                    if r.valid() {
                        area.set(Some(r));
                    }
                }
            }
        });
    });
    let dimensions = area().map(|r| r.fit(aspect().unwrap_or(16.0 / 9.0)));
    use_effect(use_reactive!(|dimensions, scale| {
        if let (Some(rect), Some(area)) = (dimensions, area()) {
            let mut z = zoom.write();
            z.image = (rect.w / scale, rect.h / scale);
            z.viewport = (area.w / scale, area.h / scale);
            z.bound();
        }
    }));
    crate::features::back::use_back_handler(move || {
        close(app);
        true
    });
    let geom = dimensions
        .map(|r| r.source_style(if reduced { None } else { origin() }, scale))
        .unwrap_or_default();
    let size = dimensions
        .map(|r| {
            let a = area().unwrap_or(r);
            format!(
                "width:{}px;height:{}px;--reveal-x:{}px;--reveal-y:{}px;",
                r.w / scale,
                r.h / scale,
                (r.w - a.w) / 2.0 / scale,
                (r.h - a.h) / 2.0 / scale
            )
        })
        .unwrap_or_else(|| "width:100%;height:100%;".into());
    let coordinate = move |x: f64, y: f64| {
        let (cx, cy) = area().unwrap_or_default().center();
        ((x - cx) / scale, (y - cy) / scale)
    };
    let z = zoom.read().clone();
    let percent = (z.scale * 100.0).round() as u32;
    rsx! {
        Div { class:"image-preview-layer", role:"dialog",aria_modal:"true",aria_label:if is_video {"Video preview"}else{"Image preview"},
            "data-open":shown().to_string(),"data-reduced":reduced.to_string(),
            onkeydown:move |event:KeyboardEvent| {match event.key() {
                Key::Escape=>{event.prevent_default();event.stop_propagation();close(app);},
                Key::ArrowLeft|Key::ArrowRight|Key::ArrowUp|Key::ArrowDown if !is_video=>{
                    event.prevent_default();let mut z=zoom.write();match event.key(){Key::ArrowLeft=>z.x+=48.0,Key::ArrowRight=>z.x-=48.0,Key::ArrowUp=>z.y+=48.0,_=>z.y-=48.0};z.bound();
                },_=>{}
            }},
            Div {class:"image-preview-toolbar",
                span {class:"image-preview-name","{request.file.name}"}
                Button {class:"image-preview-control",r#type:"button",aria_label:if is_video {"Close video preview"}else{"Close image preview"},autofocus:true,
                    onclick:move |_|close(app),crate::features::settings_controls::SettingsBackIcon {}}
            }
            Div {class:"image-preview-stage", "data-ready":ready.to_string(),
                onclick:move |_|if !is_video && !zoom.peek().dragged {close(app);},
                onmounted:move |e|{stage_node.set(Some(e));measure.call(());},onresize:move |_|{measure.call(());},
                onpointerdown:move |e:PointerEvent|{if !is_video && !closing {let p=e.client_coordinates();let (x,y)=coordinate(p.x,p.y);zoom.write().down(e.pointer_id(),x,y);}},
                onpointermove:move |e:PointerEvent|{if !is_video && !closing {let p=e.client_coordinates();let(x,y)=coordinate(p.x,p.y);zoom.write().moved(e.pointer_id(),x,y);}},
                onpointerup:move |e:PointerEvent|zoom.write().up(e.pointer_id()),
                onpointercancel:move |_|zoom.write().cancel(),
                onpointerleave:move |e:PointerEvent|if e.pointer_type()=="mouse" {zoom.write().cancel();},
                onwheel:move |e:WheelEvent|{if is_video || closing {return;}e.prevent_default();e.stop_propagation();
                    use dioxus::html::geometry::WheelDelta;
                    let delta=match e.delta(){WheelDelta::Pixels(v)=>v.y,WheelDelta::Lines(v)=>v.y*16.0,WheelDelta::Pages(v)=>v.y*300.0};
                    let p=e.client_coordinates();let(x,y)=coordinate(p.x,p.y);let next=zoom.peek().scale*(-delta*0.002).exp();zoom.write().around(next,x,y);
                },
                if let Some(image)=image.as_ref() {
                    img {class:"image-preview-measure",src:"{image}",alt:"",aria_hidden:"true",
                        onmounted:move |e|{image_node.set(Some(e));measure_image.call(());},
                        onload:move |_|{image_failed.set(false);measure_image.call(());},
                        onerror:move |_|image_failed.set(true),
                    }
                }
                if !ready {span {class:"media-loading-spinner",role:"status",aria_label:"Loading preview"}}
                if started() { Div {class:"media-origin-plane",style:"{size}{geom}","data-open":shown().to_string(),"data-ready":ready.to_string(),"data-reduced":reduced.to_string(),
                    Div {class:"image-preview-canvas",style:format!("transform:translate3d({}px,{}px,0) scale({});",z.x,z.y,z.scale),"data-tracking":z.tracking().to_string(),
                        if let Some(image)=image.clone().filter(|_|!image_failed()) {
                            img {class:"image-preview-image",src:"{image}",alt:"{request.file.name}",draggable:"false",
                                onclick:move |e:MouseEvent|e.stop_propagation(),
                                ondoubleclick:move |e:MouseEvent|{if is_video || closing {return;}let p=e.client_coordinates();let(x,y)=coordinate(p.x,p.y);let next=if zoom.peek().scale>1.0{1.0}else{2.5};zoom.write().around(next,x,y);}
                            }
                        }
                        if is_video && playing() {
                            super::video::Player {key:"{video_file.id}:{video_file.size}",app,file:video_file,local:request.video,poster:image.clone()}
                        }
                        if !image_ready && !is_video {span {class:"media-preview-error",role:"status","Image preview unavailable"}}
                    }
                } }
            }
            if !is_video {Div {class:"image-preview-zoom",role:"group",aria_label:"Image zoom",
                Button {class:"image-preview-control",aria_label:"Zoom out",disabled:z.scale<=1.0 || closing,onclick:move |_|{let next=zoom.peek().scale-0.5;zoom.write().around(next,0.0,0.0);},"−"}
                Button {class:"image-preview-fit",aria_label:"Fit image",onclick:move |_|zoom.write().fit(),if percent==100 {"Fit"}else{"{percent}%"}}
                Button {class:"image-preview-control",aria_label:"Zoom in",disabled:z.scale>=8.0 || closing,onclick:move |_|{let next=zoom.peek().scale+0.5;zoom.write().around(next,0.0,0.0);},"+"}
            }}
        }
    }
}
