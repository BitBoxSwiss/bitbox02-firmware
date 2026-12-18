// SPDX-License-Identifier: Apache-2.0

use crate::EDITION;
use crate::backend::{BG, Backend, GEOMETRY, NAME, SimulatorHal};
use crate::core::SimulatorLoop;
use femtovg::{Canvas, ImageFlags, ImageId, ImageSource, renderer::OpenGl};

use std::error::Error;
use std::num::NonZeroU32;
use std::rc::Rc;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::raw_window_handle::HasWindowHandle;
use winit::window::{Window, WindowId};

use glutin::config::ConfigTemplateBuilder;
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext,
};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, WindowSurface};
use glutin_winit::DisplayBuilder;

use tracing::{debug, info};

struct App {
    bitbox: SimulatorHal,
    backend: Backend,
    display: Option<Display>,
    simulator: SimulatorLoop,
    error: Option<std::io::Error>,
}

impl App {
    fn new(bitbox: SimulatorHal, simulator: SimulatorLoop) -> App {
        App {
            bitbox,
            backend: Backend::default(),
            display: None,
            simulator,
            error: None,
        }
    }
}

struct Display {
    // Drop the canvas while its GL context and window are still alive.
    canvas: Canvas<OpenGl>,
    bg: ImageId,
    gl_context: PossiblyCurrentContext,
    surface: Surface<WindowSurface>,
    window: Rc<Window>,
}

impl Display {
    fn new(
        event_loop: &ActiveEventLoop,
        backend: &mut Backend,
        bitbox: &mut SimulatorHal,
    ) -> Result<Self, Box<dyn Error>> {
        let (width, height) = GEOMETRY.window_size();
        let w_attr = Window::default_attributes()
            .with_inner_size(LogicalSize::new(
                (width as f64 * GEOMETRY.initial_scale) as u32,
                (height as f64 * GEOMETRY.initial_scale) as u32,
            ))
            .with_title(format!("Graphical {NAME} Simulator ({EDITION})"));

        let (window, gl_config) = {
            let template = ConfigTemplateBuilder::new();
            let (window, gl_config) = DisplayBuilder::new()
                .with_window_attributes(Some(w_attr))
                .build(event_loop, template, |mut configs| configs.next().unwrap())?;
            (Rc::new(window.unwrap()), gl_config)
        };

        let raw_window_handle = Some(window.window_handle().unwrap().as_ref().clone());

        let gl_display = gl_config.display();

        let context_attributes = ContextAttributesBuilder::new().build(raw_window_handle);
        let fallback_context_attributes = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::Gles(None))
            .build(raw_window_handle);
        let not_current_gl_context = unsafe {
            gl_display
                .create_context(&gl_config, &context_attributes)
                .unwrap_or_else(|_| {
                    gl_display
                        .create_context(&gl_config, &fallback_context_attributes)
                        .expect("failed to create context")
                })
        };

        let (width, height): (u32, u32) = window.inner_size().into();
        let raw_window_handle = window.window_handle().unwrap().as_ref().clone();
        let attrs = SurfaceAttributesBuilder::<glutin::surface::WindowSurface>::new().build(
            raw_window_handle,
            NonZeroU32::new(width).unwrap(),
            NonZeroU32::new(height).unwrap(),
        );

        let surface = unsafe {
            gl_config
                .display()
                .create_window_surface(&gl_config, &attrs)
                .unwrap()
        };

        let gl_context = not_current_gl_context.make_current(&surface).unwrap();

        let renderer =
            unsafe { OpenGl::new_from_function_cstr(|s| gl_display.get_proc_address(s).cast()) }
                .expect("Cannot create renderer");

        let mut canvas = Canvas::new(renderer).expect("Cannot create canvas");
        canvas.set_size(width, height, window.scale_factor() as f32);

        let window_id = window.id();
        info!("Created window {window_id:?}");

        let bg_orig = image::load_from_memory(BG).unwrap();
        debug!("image: {} {}", bg_orig.width(), bg_orig.height());
        let bg = canvas
            .create_image(
                ImageSource::try_from(&bg_orig).unwrap(),
                ImageFlags::NEAREST,
            )
            .unwrap();

        backend.init_display(&mut canvas, window.clone(), bitbox);
        info!("window created");
        Ok(Self {
            canvas,
            bg,
            gl_context,
            surface,
            window,
        })
    }

    fn redraw(&mut self, backend: &mut Backend) {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.canvas
            .set_size(size.width, size.height, self.window.scale_factor() as f32);
        GEOMETRY.render_background(&mut self.canvas, self.bg, size);
        backend.render(&mut self.canvas, GEOMETRY.screen_rect(size));
        self.canvas.flush_to_surface(&());
        self.surface.swap_buffers(&self.gl_context).unwrap();
    }
}

impl ApplicationHandler for App {
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match (event, &mut self.display) {
            (WindowEvent::CloseRequested, _) => event_loop.exit(),
            (_, None) => {}
            (WindowEvent::RedrawRequested, Some(display)) => display.redraw(&mut self.backend),
            (WindowEvent::Resized(PhysicalSize { width, height }), Some(display)) => {
                if let Some(width) = NonZeroU32::new(width)
                    && let Some(height) = NonZeroU32::new(height)
                {
                    display.surface.resize(&display.gl_context, width, height);
                }
            }
            (event, Some(display)) => self.backend.input(&display.window, event),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(display) = &mut self.display else {
            return;
        };
        match self
            .simulator
            .poll(|now| self.backend.poll(now, &mut display.canvas, &display.window))
        {
            Ok(Some(deadline)) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            Ok(None) => event_loop.exit(),
            Err(err) => {
                self.error = Some(err);
                event_loop.exit();
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.display.is_none() {
            self.display = Some(
                Display::new(event_loop, &mut self.backend, &mut self.bitbox)
                    .expect("failed to create initial window"),
            );
        }
    }
}

pub fn run(args: &crate::Args) -> Result<(), Box<dyn Error>> {
    let mut bitbox = Backend::init_hal()?;
    let simulator = SimulatorLoop::new(args, &mut bitbox)?;
    let mut app = App::new(bitbox, simulator);
    if let Some(port) = args.input_port {
        app.backend.listen_for_input(port)?;
    }
    let event_loop = EventLoop::new()?;
    event_loop.run_app(&mut app)?;
    if let Some(error) = app.error.take() {
        return Err(error.into());
    }
    Ok(())
}
