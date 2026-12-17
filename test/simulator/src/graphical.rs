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
    window: Option<Rc<Window>>,
    surface: Option<Surface<WindowSurface>>,
    gl_context: Option<PossiblyCurrentContext>,
    canvas: Option<Canvas<OpenGl>>,
    bg: Option<ImageId>,
    simulator: SimulatorLoop<SimulatorHal>,
    error: Option<std::io::Error>,
}

impl App {
    fn new(bitbox: SimulatorHal, simulator: SimulatorLoop<SimulatorHal>) -> App {
        App {
            bitbox,
            backend: Backend::default(),
            window: Default::default(),
            surface: Default::default(),
            gl_context: Default::default(),
            canvas: Default::default(),
            bg: Default::default(),
            simulator,
            error: None,
        }
    }

    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<WindowId, Box<dyn Error>> {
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
        let mut not_current_gl_context = Some(unsafe {
            gl_display
                .create_context(&gl_config, &context_attributes)
                .unwrap_or_else(|_| {
                    gl_display
                        .create_context(&gl_config, &fallback_context_attributes)
                        .expect("failed to create context")
                })
        });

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

        let gl_context = not_current_gl_context
            .take()
            .unwrap()
            .make_current(&surface)
            .unwrap();

        let renderer =
            unsafe { OpenGl::new_from_function_cstr(|s| gl_display.get_proc_address(s).cast()) }
                .expect("Cannot create renderer");

        let mut canvas = Canvas::new(renderer).expect("Cannot create canvas");
        canvas.set_size(width, height, window.scale_factor() as f32);

        let window_id = window.id();
        info!("Created window {window_id:?}");

        let bg_orig = image::load_from_memory(BG).unwrap();
        debug!("image: {} {}", bg_orig.width(), bg_orig.height());
        let bg_id = canvas
            .create_image(
                ImageSource::try_from(&bg_orig).unwrap(),
                ImageFlags::NEAREST,
            )
            .unwrap();

        self.backend
            .init_display(&mut canvas, window.clone(), &mut self.bitbox);
        self.window.replace(window);
        self.surface.replace(surface);
        self.gl_context.replace(gl_context);
        self.canvas.replace(canvas);
        self.bg.replace(bg_id);
        info!("window created");
        Ok(window_id)
    }
}

impl ApplicationHandler for App {
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Some(surface) = &mut self.surface
                    && let Some(canvas) = &mut self.canvas
                    && let Some(gl_context) = &mut self.gl_context
                    && let Some(bg_id) = self.bg
                    && let Some(window) = &self.window
                {
                    let size = window.inner_size();
                    if size.width == 0 || size.height == 0 {
                        return;
                    }
                    canvas.set_size(size.width, size.height, window.scale_factor() as f32);
                    GEOMETRY.render_background(canvas, bg_id, size);
                    self.backend.render(canvas, GEOMETRY.screen_rect(size));
                    canvas.flush_to_surface(&());
                    surface.swap_buffers(gl_context).unwrap();
                }
            }
            WindowEvent::Resized(PhysicalSize { width, height }) => {
                if let Some(surface) = &mut self.surface
                    && let Some(gl_context) = &mut self.gl_context
                    && let Some(width) = NonZeroU32::new(width)
                    && let Some(height) = NonZeroU32::new(height)
                {
                    surface.resize(gl_context, width, height);
                }
            }
            event => {
                if let Some(window) = &self.window {
                    self.backend.input(window, event);
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(canvas), Some(window)) = (&mut self.canvas, &self.window) else {
            return;
        };
        match self
            .simulator
            .poll(|now| self.backend.poll(now, canvas, window))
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
        if self.window.is_some() {
            return;
        }
        self.create_window(event_loop)
            .expect("failed to create initial window");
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
