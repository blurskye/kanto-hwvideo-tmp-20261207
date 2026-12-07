use dioxus::prelude::*;

#[component]
pub(super) fn IconImage() -> Element {
    rsx! {
        svg { view_box: "0 0 24 24", class: "attachment-svg [width:26px] [height:26px] stroke-current [stroke-width:1.9] fill-none [stroke-linecap:round] [stroke-linejoin:round]", fill: "none", stroke: "currentColor", stroke_width: "1.9", stroke_linecap: "round", stroke_linejoin: "round",
            rect { x: "4", y: "5", width: "16", height: "14", rx: "2" }
            circle { cx: "9", cy: "10", r: "1.5" }
            path { d: "M20 15l-4-4-5 5-2-2-5 5" }
        }
    }
}

#[component]
pub(super) fn IconFiles() -> Element {
    rsx! {
        svg { view_box: "0 0 24 24", class: "attachment-svg [width:26px] [height:26px] stroke-current [stroke-width:1.9] fill-none [stroke-linecap:round] [stroke-linejoin:round]", fill: "none", stroke: "currentColor", stroke_width: "1.9", stroke_linecap: "round", stroke_linejoin: "round",
            path { d: "M4 7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7Z" }
        }
    }
}
