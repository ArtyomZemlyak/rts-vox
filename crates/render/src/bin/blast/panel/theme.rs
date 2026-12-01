//! Signal tokens: shared semantics, distinct pixel/optical/service registers.
use bevy::prelude::*;
use bevy::text::{FontSmoothing, FontVariationTag, FontVariations, FontWeight};
#[allow(dead_code)]
pub const GRID:f32=4.;
#[allow(dead_code)]
pub const SPACE:f32=8.;
pub const CORNER:f32=6.;
pub const HAIRLINE:f32=1.;
#[allow(dead_code)]
pub const PIXEL_LINE:f32=2.;
pub const TYPE_SCALE:[f32;6]=[12.,14.,16.,20.,28.,40.];
pub const PRESS_SECONDS:f32=0.09;
pub const HOVER_SECONDS:f32=0.09;
pub const REVEAL_SECONDS:f32=0.22;
pub const TRANSITION_SECONDS:f32=0.32;
pub const AMBER:Color=Color::srgb(1.0,0.70,0.40);
pub const CYAN:Color=Color::srgb(0.48,0.83,0.90);
// Quiet structural ink; saturated cyan is reserved for focus and live state.
pub const INSTRUMENT:Color=Color::srgb(0.72,0.82,0.86);
pub const LAVENDER:Color=Color::srgb(0.70,0.75,0.84);
pub const DANGER:Color=Color::srgb(0.97,0.34,0.30);
// Text over terrain needs a brighter ink than a solid warning accent.
pub const DANGER_TEXT:Color=Color::srgb(1.0,0.76,0.68);
pub const PANEL_GLASS:Color=Color::srgba(0.020,0.040,0.048,0.48);
pub const PANEL_SHEET:Color=Color::srgba(0.016,0.030,0.040,0.90);
pub const PANEL_TOOLTIP:Color=Color::srgba(0.030,0.065,0.075,0.72);
pub const PANEL_MODAL:Color=PANEL_SHEET;
#[derive(Component,Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Style { #[default] Pixel, Optical, Service, Crt }
#[derive(Clone,Copy)]
pub struct Palette { pub panel:Color,pub frame:Color,pub button:Color,pub hover:Color,pub active:Color,pub pressed:Color,pub text:Color,pub muted:Color }
pub const PIXEL:Palette=Palette {
 panel:PANEL_GLASS,frame:Color::srgba(0.58,0.82,0.96,0.16),
 button:Color::srgba(0.035,0.078,0.120,0.14),hover:Color::srgba(0.10,0.34,0.52,0.24),
 active:Color::srgba(0.11,0.34,0.43,0.28),pressed:Color::srgba(0.15,0.45,0.56,0.40),
 text:Color::srgb(0.93,0.96,0.97),muted:Color::srgb(0.65,0.75,0.80),
};
pub const OPTICAL:Palette=Palette {
 panel:Color::srgba(0.014,0.036,0.054,0.50),frame:Color::srgba(0.54,0.84,0.96,0.22),
 button:Color::srgba(0.035,0.11,0.15,0.18),hover:Color::srgba(0.10,0.28,0.36,0.28),
 active:Color::srgba(0.10,0.34,0.44,0.36),pressed:Color::srgba(0.14,0.42,0.54,0.48),
 text:Color::srgb(0.93,0.98,1.0),muted:Color::srgb(0.60,0.78,0.86),
};
// Lab sheets carry dense inspector text over the same live world as the battle HUD.
pub const SERVICE:Palette=Palette { panel:PANEL_SHEET, ..PIXEL };
impl Style {
 pub const fn palette(self)->Palette { match self {Self::Pixel|Self::Crt=>PIXEL,Self::Optical=>OPTICAL,Self::Service=>SERVICE} }
 pub fn button(self,i:Interaction,active:bool)->Color {let p=self.palette();match i {Interaction::Pressed=>p.pressed,Interaction::Hovered=>p.hover,Interaction::None if active=>p.active,Interaction::None=>p.button}}
 pub fn border(self,active:bool)->Color {
  if active{CYAN.with_alpha(0.78)}else{Color::NONE}
 }
 pub fn interactive_border(self,i:Interaction,active:bool)->Color {
  if active{CYAN.with_alpha(0.84)}else if i!=Interaction::None{CYAN.with_alpha(0.42)}else{self.border(false)}
 }
}
// Battle/static categories are pixel by default; other callers opt in explicitly.
pub const PANEL:Color=PIXEL.panel;
pub const FRAME:Color=PIXEL.frame;
pub const BUTTON:Color=PIXEL.button;
pub const ACTIVE:Color=PIXEL.active;
pub const PRESSED:Color=PIXEL.pressed;
pub const TEXT:Color=PIXEL.text;
pub const MUTED:Color=PIXEL.muted;
#[allow(dead_code)]
pub const FOCUS:Color=CYAN;
pub const ACCENT:Color=AMBER;
pub mod service {
 use super::*;
 pub const PANEL:Color=SERVICE.panel;pub const FRAME:Color=SERVICE.frame;
 pub const BUTTON:Color=SERVICE.button;
 pub const TEXT:Color=SERVICE.text;pub const MUTED:Color=SERVICE.muted;
 pub const FOCUS:Color=CYAN;
 pub const DISABLED:Color=Color::NONE;pub const ACCENT:Color=FOCUS;
 pub fn corners(p:&mut ChildSpawnerCommands){super::corners_card(p);}
 pub fn button_background(i:Interaction,active:bool)->Color {Style::Service.button(i,active)}
}
pub fn data_font(base:&TextFont)->TextFont {
 TextFont{weight:FontWeight::NORMAL,font_smoothing:FontSmoothing::AntiAliased,
  font_variations:FontVariations::builder().set(FontVariationTag::new(b"wght"),400.).set(FontVariationTag::new(b"ELSH"),1.).set(FontVariationTag::new(b"ELGR"),1.).build(),..base.clone()}
}
#[derive(Resource,Clone)]
pub struct Fonts {pub pixel:TextFont,pub data:TextFont,pub optical:TextFont,pub service:TextFont}
impl Fonts {
 pub fn load(fonts:&mut Assets<Font>)->Self {
  let narrow=fonts.add(Font::from_bytes(include_bytes!("../../../../../../data/ui/menu/Oswald.ttf").to_vec()));
  let instrument=fonts.add(Font::from_bytes(include_bytes!("../../../../../../data/ui/menu/RobotoCondensed.ttf").to_vec()));
  let raster=fonts.add(Font::from_bytes(include_bytes!("../../../../../../data/ui/menu/Handjet.ttf").to_vec()));
  let optical=TextFont{font:narrow.clone().into(),font_size:FontSize::Px(TYPE_SCALE[1]),weight:FontWeight::LIGHT,font_smoothing:FontSmoothing::AntiAliased,font_variations:FontVariations::builder().set(FontVariationTag::new(b"wght"),300.).build(),..default()};
  let service=TextFont{font:instrument.clone().into(),weight:FontWeight::LIGHT,..optical.clone()};
  let pixel=TextFont{font:instrument.into(),font_size:FontSize::Px(TYPE_SCALE[1]),weight:FontWeight::LIGHT,font_smoothing:FontSmoothing::AntiAliased,font_variations:FontVariations::builder().set(FontVariationTag::new(b"wght"),300.).build(),..default()};
  let data=TextFont{font:raster.into(),font_size:FontSize::Px(TYPE_SCALE[1]),font_smoothing:FontSmoothing::AntiAliased,
   font_variations:FontVariations::builder().set(FontVariationTag::new(b"ELSH"),1.).set(FontVariationTag::new(b"ELGR"),1.).build(),..default()};
  Self{pixel,data,optical,service}
 }
}
/// Fixed marks; decoration never intercepts input or changes a hit rectangle.
pub fn corners(p:&mut ChildSpawnerCommands){corners_for(p,Style::Pixel);}
pub fn corners_card(p:&mut ChildSpawnerCommands){
 corners_sized(p, CORNER, Color::srgba(0.76,0.88,0.94,0.22));
}
pub fn corners_for(p:&mut ChildSpawnerCommands,style:Style){
 let ink=match style {
  Style::Optical=>Color::srgba(0.76,0.92,1.0,0.48),
  Style::Pixel|Style::Service|Style::Crt=>Color::srgba(0.76,0.89,0.96,0.24),
 };
 corners_sized(p, CORNER, ink);
}
pub fn corners_sized(p:&mut ChildSpawnerCommands,size:f32,ink:Color){
 let line=HAIRLINE;
 for (right,bottom) in [(false,false),(true,false),(false,true),(true,true)] {
  p.spawn((Node{position_type:PositionType::Absolute,
   left:if right{Val::Auto}else{px(0.)},right:if right{px(0.)}else{Val::Auto},
   top:if bottom{Val::Auto}else{px(0.)},bottom:if bottom{px(0.)}else{Val::Auto},
   width:px(size),height:px(size),border:UiRect{left:px(if right{0.}else{line}),right:px(if right{line}else{0.}),top:px(if bottom{0.}else{line}),bottom:px(if bottom{line}else{0.})},..default()},BorderColor::all(ink),Pickable::IGNORE));
 }
}
pub fn button_background(i:Interaction,active:bool)->Color{Style::Pixel.button(i,active)}
#[cfg(test)]
mod tests {
 use super::*;
 #[test]
 fn laboratory_uses_battle_ink_and_dense_inspector_sheet() {
  assert_eq!(PANEL, PANEL_GLASS);
  assert_eq!(PANEL_MODAL, PANEL_SHEET);
  for token in [PANEL_GLASS, PANEL_SHEET, OPTICAL.panel] {
   assert!(token.to_linear().red < 0.4);
  }
  assert_eq!(SERVICE.panel, PANEL_SHEET);
  assert_eq!(SERVICE.text, PIXEL.text);
  assert_eq!(service::FOCUS, CYAN);
  assert_eq!(Style::Service.border(false), Color::NONE);
 }
}
