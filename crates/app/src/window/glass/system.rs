//! The glass as macOS draws it, from 26 on, after Booster's (`internal/window/frame_darwin.go`).
//!
//! Apple documents neither the layer that shows what lies behind a window (`CABackdropLayer`) nor its filters (`CAFilter`),
//! so each is asked for first, and without them the ground is the theme's plain one, with its lights and its sparks. The
//! system's own glass bends light only at its edge, and its older materials put a gray of their own over what is behind.

use std::time::Duration;

use gpui_kit::Window;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions,
    NSColor, NSImage, NSView, NSWindowOrderingMode,
};
use objc2_core_foundation::{CFData, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColor, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSData, NSNumber, NSObjectProtocol, NSString, NSValue, ns_string};
use objc2_quartz_core::{
    CAAnimation, CABasicAnimation, CAFrameRateRange, CAGradientLayer, CALayer, CAMediaTiming, CAReplicatorLayer,
    CATransaction, CATransform3D, kCAGradientLayerRadial,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::Made;
use super::embers::kindled;
use super::water::{LAYERS, PICTURE, Pictures, Sea, Surface};
use crate::window::theme::Color;

/// The blur at the window's edge has what lies outside too.
const BEYOND: f64 = 60.0;
/// How large a tile of the surface is, in points.
const TILE: f64 = 640.0;
/// How many tiles there are in each direction, which is enough for any screen.
const TILES: isize = 14;
/// By this name the filter finds what bends the light.
const BENDS: &str = "surface";
/// Corners of a window before macOS says how round they are.
const CORNER: f64 = 10.0;

/// How a layer of a surface drifts: by how many tiles across and up in its time, and how strong it is.
struct Drift {
    across: f64,
    up: f64,
    takes: f64,
    strength: f64,
}

const WATER: [Drift; LAYERS] = [
    Drift { across: 1.0, up: 0.0, takes: 60.0, strength: 1.0 },
    Drift { across: -1.0, up: 1.0, takes: 78.0, strength: 0.6 },
];
/// Hot air rises.
const HEAT: [Drift; LAYERS] = [
    Drift { across: 0.0, up: 1.0, takes: 44.0, strength: 1.0 },
    Drift { across: -1.0, up: 2.0, takes: 118.0, strength: 0.7 },
];

struct Layers {
    /// What lies behind the window, with what bends it as a layer of its own in it.
    behind: Option<Retained<CALayer>>,
    bends: Retained<CALayer>,
    /// The light the surface gathers.
    gathers: Retained<CALayer>,
    tone: Retained<CALayer>,
    lights: [Retained<CAGradientLayer>; 2],
    embers: Retained<CALayer>,
    grain: Retained<CALayer>,
    rim: Retained<CAGradientLayer>,
    ring: Retained<CALayer>,
}

define_class!(
    // SAFETY: NSView may be subclassed, and nothing here is dropped in a way that would matter to it.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CastermGlassView"]
    #[ivars = Layers]
    struct GlassView;

    unsafe impl NSObjectProtocol for GlassView {}

    impl GlassView {
        #[unsafe(method(layout))]
        fn layout(&self) {
            // SAFETY: It is what the class overrides.
            let () = unsafe { msg_send![super(self), layout] };
            self.fit();
        }

        /// It is only looked at.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _: CGPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

impl GlassView {
    fn new(frame: CGRect, main: MainThreadMarker) -> Retained<Self> {
        let layers = Layers {
            behind: backdrop(),
            bends: CALayer::new(),
            gathers: CALayer::new(),
            tone: CALayer::new(),
            lights: [CAGradientLayer::new(), CAGradientLayer::new()],
            embers: CALayer::new(),
            grain: CALayer::new(),
            rim: CAGradientLayer::new(),
            ring: CALayer::new(),
        };
        let this = Self::alloc(main).set_ivars(layers);
        // SAFETY: This is the initializer of NSView.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        this.setWantsLayer(true);
        this.stack();
        this.fit();
        this
    }

    /// Lays the layers over each other.
    fn stack(&self) {
        let Some(root) = self.layer() else { return };
        root.setMasksToBounds(true);
        let Layers { behind, bends, gathers, tone, lights, embers, grain, rim, ring } = self.ivars();
        bends.setName(Some(&NSString::from_str(BENDS)));
        bends.setMasksToBounds(true);
        if let Some(behind) = behind {
            behind.addSublayer(bends);
            root.addSublayer(behind);
            root.addSublayer(gathers);
        }
        root.addSublayer(tone);
        for light in lights {
            // SAFETY: The constant is one of Core Animation's own.
            light.setType(unsafe { kCAGradientLayerRadial });
            root.addSublayer(light);
        }
        // Above at the left, and below at the right, where a layer counts from below.
        let ([above, below], point) = (lights, |x, y| CGPoint { x, y });
        above.setStartPoint(point(0.08, 1.06));
        above.setEndPoint(point(0.72, 0.48));
        below.setStartPoint(point(1.02, -0.04));
        below.setEndPoint(point(0.46, 0.62));
        embers.setMasksToBounds(true);
        root.addSublayer(embers);
        if let Some(grain_of) = grain_color() {
            grain.setBackgroundColor(Some(&grain_of));
        }
        // It hides the steps of 8 bits in a soft picture.
        grain.setOpacity(0.6);
        root.addSublayer(grain);
        ring.setBorderWidth(1.0);
        ring.setBorderColor(Some(&CGColor::new_generic_gray(0.0, 1.0)));
        // SAFETY: A layer in no other one is what a mask has to be.
        unsafe { rim.setMask(Some(ring)) };
        rim.setStartPoint(point(0.0, 1.0));
        rim.setEndPoint(point(1.0, 0.0));
        root.addSublayer(rim);
    }

    /// Gives every layer its place, as the window has another size.
    fn fit(&self) {
        let Some(root) = self.layer() else { return };
        let (bounds, layers) = (root.bounds(), self.ivars());
        let wide = CGRect {
            origin: CGPoint { x: -BEYOND, y: -BEYOND },
            size: CGSize { width: bounds.size.width + 2.0 * BEYOND, height: bounds.size.height + 2.0 * BEYOND },
        };
        at_once(|| {
            if let Some(behind) = &layers.behind {
                behind.setFrame(wide);
                layers.bends.setFrame(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: wide.size });
            }
            let (tone, grain, embers, gathers) = (&layers.tone, &layers.grain, &layers.embers, &layers.gathers);
            for layer in [tone, grain, embers, gathers, &layers.ring] {
                layer.setFrame(bounds);
            }
            for light in [&layers.lights[0], &layers.lights[1], &layers.rim] {
                light.setFrame(bounds);
            }
            layers.ring.setCornerRadius(self.corner());
        });
    }

    /// How round the window's corners are, which only the window knows.
    fn corner(&self) -> f64 {
        let Some(window) = self.window() else { return CORNER };
        if !window.respondsToSelector(sel!(_cornerRadius)) {
            return CORNER;
        }
        // SAFETY: It answers to the method, which gives a length.
        unsafe { msg_send![&*window, _cornerRadius] }
    }
}

/// The ground of one window.
pub struct Ground {
    view: Retained<GlassView>,
    /// What lies on the glass or is to, whether that moves, and the color of the embers if it has some.
    poured: Option<(Surface, bool, Option<Color>)>,
    /// What the glass does to what is behind it, as it was last told.
    sea: Sea,
}

impl Ground {
    pub fn lay(window: &Window) -> Option<Self> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
        // SAFETY: The handle is that of the window's own view, which lives as long as the window.
        let own: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        let window = own.window()?;
        let content = window.contentView()?;
        let view = GlassView::new(content.bounds(), MainThreadMarker::new()?);
        content.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, None);
        view.fit();
        Some(Self { view, poured: None, sea: Sea { blur: 0.0, bend: 0.0, light: 0.0 } })
    }

    /// Takes a look, and answers whether another surface is to be poured over the glass for it.
    pub fn wear(&mut self, made: &Made, melts: Duration) -> bool {
        let layers = self.view.ivars();
        self.keep_bright(made);
        let embers = (made.surface == Surface::Heat).then_some(made.backdrop.lights[0]);
        let is_another = self.poured.replace((made.surface, made.moves, embers)) != self.poured;
        if is_another {
            at_once(|| {
                [&layers.bends, &layers.gathers, &layers.embers].into_iter().for_each(|layer| clear(layer));
                if let Some(color) = embers {
                    layers.embers.addSublayer(&kindled(color, layers.embers.bounds().size, made.moves));
                }
            });
        }
        self.sea = made.sea;
        at_once(|| self.bend());
        let tone = if layers.behind.is_some() { made.backdrop.tone } else { made.backdrop.plain };
        melting(melts, || {
            layers.tone.setBackgroundColor(Some(&painted(tone)));
            for (light, color) in layers.lights.iter().zip(made.backdrop.lights) {
                paint(light, &[color, color.at(0.0)]);
            }
            let white = |shares: [f64; 4]| shares.map(|share| Color::WHITE.at(share));
            let rim = if made.is_bright { [0.95, 0.5, 0.5, 0.8] } else { [0.5, 0.09, 0.09, 0.28] };
            paint(&layers.rim, &white(rim));
            let places = [0.0, 0.24, 0.7, 1.0].map(NSNumber::new_f64);
            layers.rim.setLocations(Some(&NSArray::from_retained_slice(&places)));
        });
        is_another && layers.behind.is_some()
    }

    /// Lays the pictures of a surface on the glass.
    pub fn pour(&self, pictures: &[Pictures], surface: Surface, moves: bool) {
        let layers = self.view.ivars();
        let drifts = drifts_of(surface);
        at_once(|| {
            for (picture, drift) in pictures.iter().zip(drifts) {
                let below = flow(&picture.bends, 0.0, drift, moves);
                below.setOpacity(drift.strength as f32);
                layers.bends.addSublayer(&below);
                let above = flow(&picture.gathers, -BEYOND, drift, moves);
                // SAFETY: It is the name of a filter that Core Animation knows.
                unsafe { above.setCompositingFilter(Some(ns_string!("overlayBlendMode"))) };
                layers.gathers.addSublayer(&above);
            }
            self.bend();
        });
    }

    /// Blurs what lies behind the window and bends it, and shows a share of the light. A last soft blur hides what the bend
    /// leaves unbent.
    fn bend(&self) {
        let (layers, sea) = (self.view.ivars(), &self.sea);
        let Some(behind) = &layers.behind else { return };
        // SAFETY: Nobody else changes the layers meanwhile.
        let gathers = unsafe { layers.gathers.sublayers() };
        // Without the pictures there is nothing that says how far each point is to move, and all of it would by the same.
        let is_poured = gathers.as_ref().is_some_and(|layers| !layers.is_empty());
        let mut filters = Vec::new();
        if sea.blur > 0.0 {
            filters.extend(blurred(sea.blur));
        }
        if sea.bend > 0.0
            && is_poured
            && let Some(bent) = filter("displacementMap")
        {
            set(&bent, "inputSourceSublayerName", &NSString::from_str(BENDS));
            set(&bent, "inputAmount", &NSNumber::new_f64(sea.bend));
            set(&bent, "inputOffset", &NSValue::new(CGPoint { x: 0.5, y: 0.5 }));
            filters.push(bent);
            if sea.blur > 0.0 {
                filters.extend(blurred(sea.blur.min(4.0)));
            }
        }
        layers.bends.setHidden(sea.bend <= 0.0);
        layers.gathers.setHidden(sea.light <= 0.0);
        let drifts = self.poured.map(|(surface, ..)| drifts_of(surface)).unwrap_or(&WATER);
        for (light, drift) in gathers.iter().flatten().zip(drifts) {
            light.setOpacity((sea.light * drift.strength) as f32);
        }
        // SAFETY: All of them are filters.
        unsafe { behind.setFilters(Some(&NSArray::from_retained_slice(&filters))) };
    }

    /// Tells the system whether words on the window are dark, for what it draws itself. A window that was told hears no more
    /// of the system's own change from light to dark.
    fn keep_bright(&self, made: &Made) {
        let Some(window) = self.view.window() else { return };
        if made.follows_system {
            return window.setAppearance(None);
        }
        // SAFETY: Both are names of the system's.
        let name = unsafe { if made.is_bright { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
        if window.appearance().is_none_or(|appearance| *appearance.name() != *name) {
            window.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        }
    }
}

/// The layer that shows what lies behind the window, where the system has it and all that is done with it.
fn backdrop() -> Option<Retained<CALayer>> {
    if !objc2::available!(macos = 26.0) {
        return None;
    }
    let class = AnyClass::get(c"CABackdropLayer")?;
    filter("displacementMap")?;
    // SAFETY: It is a kind of layer.
    let layer: Retained<CALayer> = unsafe { msg_send![class, layer] };
    set(&layer, "scale", &NSNumber::new_f64(0.5));
    Some(layer)
}

fn filter(kind: &str) -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"CAFilter")?;
    // SAFETY: The class answers to it where it is there, and with nothing for a kind it does not know.
    unsafe { msg_send![class, filterWithType: &*NSString::from_str(kind)] }
}

fn blurred(radius: f64) -> Option<Retained<AnyObject>> {
    let blur = filter("gaussianBlur")?;
    set(&blur, "inputRadius", &NSNumber::new_f64(radius));
    set(&blur, "inputNormalizeEdges", &NSNumber::new_bool(true));
    Some(blur)
}

fn set(object: &AnyObject, key: &str, value: &AnyObject) {
    // SAFETY: Each key is one of what it is set on, and takes this kind of value.
    unsafe { msg_send![object, setValue: value, forKey: &*NSString::from_str(key)] }
}

fn drifts_of(surface: Surface) -> &'static [Drift; LAYERS] {
    if surface == Surface::Water { &WATER } else { &HEAT }
}

fn clear(layer: &CALayer) {
    // SAFETY: Nobody else changes the layers meanwhile, and the array is a copy, as it changes with what is in it.
    let old = unsafe { layer.sublayers() }.map(|layers| layers.to_vec()).unwrap_or_default();
    old.iter().for_each(|layer| layer.removeFromSuperlayer());
}

/// Lays a picture as tiles over the whole screen, from a place on, and lets them drift.
fn flow(picture: &[u8], from: f64, drift: &Drift, moves: bool) -> Retained<CALayer> {
    let tile = CALayer::new();
    if let Some(picture) = picture_of(picture, PICTURE, false) {
        show(&tile, &picture);
    }
    let size = CGSize { width: TILE, height: TILE };
    tile.setFrame(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size });
    let (row, all) = (CAReplicatorLayer::new(), CAReplicatorLayer::new());
    row.setInstanceCount(TILES);
    row.setInstanceTransform(CATransform3D::new_translation(TILE, 0.0, 0.0));
    row.addSublayer(&tile);
    all.setInstanceCount(TILES);
    all.setInstanceTransform(CATransform3D::new_translation(0.0, TILE, 0.0));
    all.addSublayer(&row);
    // As far as it drifts, there are tiles beyond the window.
    let start = CGPoint { x: from - TILE * drift.across.max(1.0), y: from - TILE * drift.up.max(1.0) };
    all.setPosition(start);
    if moves {
        let along = CABasicAnimation::animationWithKeyPath(Some(ns_string!("position")));
        let by = NSValue::new(CGPoint { x: drift.across * TILE, y: drift.up * TILE });
        // SAFETY: A position is moved by a point.
        unsafe { along.setByValue(Some(&by)) };
        forever(&along, drift.takes);
        all.addAnimation_forKey(&along, Some(ns_string!("drift")));
    }
    Retained::into_super(all)
}

/// Has an animation go on without end. A slow one needs few pictures a second.
pub fn forever(animation: &CAAnimation, takes: f64) {
    animation.setDuration(takes);
    animation.setRepeatCount(f32::INFINITY);
    animation.setPreferredFrameRateRange(CAFrameRateRange { minimum: 10.0, maximum: 30.0, preferred: 24.0 });
}

/// A picture of four bytes a pixel, whose alpha counts if it `is_clear`.
pub fn picture_of(pixels: &[u8], size: usize, is_clear: bool) -> Option<objc2_core_foundation::CFRetained<CGImage>> {
    let data = CFData::from_bytes(pixels);
    let from = CGDataProvider::with_cf_data(Some(&data))?;
    // SAFETY: The name is one of Core Graphics' own.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let alpha = if is_clear { CGImageAlphaInfo::PremultipliedLast } else { CGImageAlphaInfo::NoneSkipLast };
    let (info, intent) = (CGBitmapInfo(alpha.0), CGColorRenderingIntent::RenderingIntentDefault);
    // SAFETY: The data is as long as the picture says, and there is nothing to decode.
    unsafe {
        CGImage::new(size, size, 8, 32, size * 4, Some(&space), info, Some(&from), std::ptr::null(), true, intent)
    }
}

pub fn show(layer: &CALayer, picture: &CGImage) {
    let picture: &AnyObject = picture.as_ref();
    // SAFETY: An image is what a layer shows.
    unsafe { layer.setContents(Some(picture)) };
}

/// A color as the system has it.
pub fn painted(color: Color) -> objc2_core_foundation::CFRetained<CGColor> {
    let [r, g, b] = color.screen();
    CGColor::new_srgb(r, g, b, color.alpha)
}

pub fn paint(gradient: &CAGradientLayer, colors: &[Color]) {
    let colors: Vec<_> = colors.iter().map(|color| painted(*color)).collect();
    let colors: Vec<&AnyObject> = colors
        .iter()
        .map(|color| {
            let color: &CGColor = color;
            color.as_ref()
        })
        .collect();
    // SAFETY: All of them are colors.
    unsafe { gradient.setColors(Some(&NSArray::from_slice(&colors))) };
}

/// The grain of the glass, as a color that is a pattern.
fn grain_color() -> Option<Retained<CGColor>> {
    let data = NSData::with_bytes(include_bytes!("../../../../../assets/grain.png"));
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    Some(NSColor::colorWithPatternImage(&image).CGColor())
}

/// Changes layers without the motion they would do that with on their own.
fn at_once(act: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    act();
    CATransaction::commit();
}

/// Changes layers over some time.
fn melting(takes: Duration, act: impl FnOnce()) {
    if takes.is_zero() {
        return at_once(act);
    }
    CATransaction::begin();
    CATransaction::setAnimationDuration(takes.as_secs_f64());
    act();
    CATransaction::commit();
}
