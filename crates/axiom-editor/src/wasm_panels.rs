//! Editor host for WASM plugins: replaceable tool roles, floating plugin
//! panels and the WASM part of Settings → Plugins.
//!
//! Panels are declarative UI trees (`axiom_plugin_sdk::ui::Ui`) fetched from
//! `<ns>.ui_panel` before each frame; user actions are queued during the
//! frame and sent to `<ns>.ui_event` afterwards, the same commands an agent
//! would use. Graphs and trees are drawn and edited here; plugins only own
//! the model.
//!
//! Editor tools are WASM plugins for the roles in [`TOOL_ROLES`]: the
//! editor passes each role's context (from a native `project_session.*`
//! read command) to `ui_panel` and draws the result in the tool's tab; the
//! Inspector tab is the `inspector_view` provider followed by the section
//! providers for the selected object.
use crate::i18n::t;
use crate::object_select::select;
use crate::shell::ProjectSession;
use axiom_core::Engine;
use axiom_plugin_sdk::ui::{Edge, Graph, GraphAction, Ui};
use axiom_wasm::{HostConfig, PluginStatus, State, WasmHost};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

const NODE_WIDTH: f32 = 160.0;
const HEADER: f32 = 24.0;
const PIN_ROW: f32 = 20.0;
const PIN_RADIUS: f32 = 5.0;
const MAX_DEPTH: usize = 32;
const MAX_CHILDREN: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PanelKey {
    pub namespace: String,
    pub id: String,
}

use crate::wasm_widgets::Event;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolKind {
    /// A dock tab; context needs no input.
    Tab,
    /// An Inspector section; context is fetched for the selected object.
    Section,
    /// An Inspector section for the selected resource (asset inspector);
    /// context is fetched with `{path}`.
    FileSection,
    /// The Add Object window, drawn only while it is open.
    Catalog,
}

/// An editor tool role provided by a WASM plugin.
pub(crate) struct ToolRole {
    /// Role name in the plugin manifest and contract.
    pub role: &'static str,
    /// Name shown in Settings.
    pub title: &'static str,
    /// Panel id passed to `ui_panel` / `ui_event`.
    pub panel: &'static str,
    /// Native read command whose result is passed as `context`.
    pub context: &'static str,
    pub kind: ToolKind,
}

pub(crate) const HIERARCHY_TOOL: &str = "hierarchy_view";
const INSPECTOR_TOOL: &str = "inspector_view";
const EXPLORER_TOOL: &str = "explorer_view";
const CAMERA_TOOL: &str = "camera_section";
const LIGHT_TOOL: &str = "light_section";
const AUDIO_TOOL: &str = "audio_section";
const AUDIO_EFFECTS_TOOL: &str = "audio_effects_section";
const EVENT_SYSTEM_TOOL: &str = "event_system_section";
const INPUT_MODULE_TOOL: &str = "standalone_input_module_section";
const PHYSICS_RAYCASTER_TOOL: &str = "physics_raycaster_section";
const GRAPHIC_RAYCASTER_TOOL: &str = "graphic_raycaster_section";
const EVENT_TRIGGER_TOOL: &str = "event_trigger_section";
const PLAYER_INPUT_TOOL: &str = "player_input_section";
const PLAYER_MANAGER_TOOL: &str = "player_input_manager_section";
const RECT_TRANSFORM_TOOL: &str = "rect_transform_section";
const CANVAS_TOOL: &str = "canvas_section";
const CANVAS_SCALER_TOOL: &str = "canvas_scaler_section";
const CANVAS_GROUP_TOOL: &str = "canvas_group_section";
const HORIZONTAL_GROUP_TOOL: &str = "horizontal_layout_group_section";
const VERTICAL_GROUP_TOOL: &str = "vertical_layout_group_section";
const GRID_GROUP_TOOL: &str = "grid_layout_group_section";
const LAYOUT_ELEMENT_TOOL: &str = "layout_element_section";
const CONTENT_FITTER_TOOL: &str = "content_size_fitter_section";
const ASPECT_FITTER_TOOL: &str = "aspect_ratio_fitter_section";
const UI_IMAGE_TOOL: &str = "image_section";
const UI_RAW_IMAGE_TOOL: &str = "raw_image_section";
const UI_TEXT_TOOL: &str = "text_section";
const UI_MASK_TOOL: &str = "mask_section";
const UI_RECT_MASK_TOOL: &str = "rect_mask_2d_section";
const UI_OUTLINE_TOOL: &str = "outline_section";
const UI_SHADOW_TOOL: &str = "shadow_section";
const UI_POSITION_UV1_TOOL: &str = "position_as_uv1_section";
const UI_SELECTABLE_TOOL: &str = "selectable_section";
const UI_BUTTON_TOOL: &str = "button_section";
const UI_TOGGLE_TOOL: &str = "toggle_section";
const UI_TOGGLE_GROUP_TOOL: &str = "toggle_group_section";
const UI_SLIDER_TOOL: &str = "slider_section";
const UI_SCROLLBAR_TOOL: &str = "scrollbar_section";
const UI_SCROLL_RECT_TOOL: &str = "scroll_rect_section";
const UI_DROPDOWN_TOOL: &str = "dropdown_section";
const UI_INPUT_FIELD_TOOL: &str = "input_field_section";
const MESH_FILTER_TOOL: &str = "mesh_filter_section";
const MESH_RENDERER_TOOL: &str = "mesh_renderer_section";
const SKINNED_RENDERER_TOOL: &str = "skinned_mesh_renderer_section";
const NAV_AGENT_TOOL: &str = "nav_mesh_agent_section";
const NAV_OBSTACLE_TOOL: &str = "nav_mesh_obstacle_section";
const OFF_MESH_LINK_TOOL: &str = "off_mesh_link_section";
const AIM_TOOL: &str = "aim_constraint_section";
const LOOK_AT_TOOL: &str = "look_at_constraint_section";
const PARENT_CONSTRAINT_TOOL: &str = "parent_constraint_section";
const POSITION_CONSTRAINT_TOOL: &str = "position_constraint_section";
const ROTATION_CONSTRAINT_TOOL: &str = "rotation_constraint_section";
const SCALE_CONSTRAINT_TOOL: &str = "scale_constraint_section";
const ANIMATION_TOOL: &str = "animation_section";
const BILLBOARD_TOOL: &str = "billboard_renderer_section";
const SPRITE_SHAPE_TOOL: &str = "sprite_shape_renderer_section";
const SPRITE_MASK_TOOL: &str = "sprite_mask_section";
const FORCE_FIELD_TOOL: &str = "particle_system_force_field_section";
const WIND_ZONE_TOOL: &str = "wind_zone_section";
const GRID_TOOL: &str = "grid_section";
const VOLUME_TOOL: &str = "volume_section";
const TERRAIN_TOOL: &str = "terrain_section";
const FLARE_LAYER_TOOL: &str = "flare_layer_section";
const LOD_GROUP_TOOL: &str = "lod_group_section";
const LIGHT_ANCHOR_TOOL: &str = "light_anchor_section";
const LIGHT_PROBE_GROUP_TOOL: &str = "light_probe_group_section";
const PROXY_VOLUME_TOOL: &str = "light_probe_proxy_volume_section";
const OCCLUSION_AREA_TOOL: &str = "occlusion_area_section";
const OCCLUSION_PORTAL_TOOL: &str = "occlusion_portal_section";
const REFLECTION_PROBE_TOOL: &str = "reflection_probe_section";
const SKYBOX_TOOL: &str = "skybox_section";
const SORTING_GROUP_TOOL: &str = "sorting_group_section";
const SPRITE_RENDERER_TOOL: &str = "sprite_renderer_section";
const STREAMING_CONTROLLER_TOOL: &str = "streaming_controller_section";
const DECAL_PROJECTOR_TOOL: &str = "decal_projector_section";
const CANVAS_RENDERER_TOOL: &str = "canvas_renderer_section";
const TEXT_MESH_TOOL: &str = "text_mesh_section";
const TILEMAP_TOOL: &str = "tilemap_section";
const TILEMAP_RENDERER_TOOL: &str = "tilemap_renderer_section";
const VIDEO_PLAYER_TOOL: &str = "video_player_section";
const DIRECTOR_TOOL: &str = "playable_director_section";
const UI_DOCUMENT_TOOL: &str = "ui_document_section";
const HALO_TOOL: &str = "halo_section";
const LENS_FLARE_TOOL: &str = "lens_flare_section";
const LINE_TOOL: &str = "line_renderer_section";
const TRAIL_TOOL: &str = "trail_renderer_section";
const PROJECTOR_TOOL: &str = "projector_section";
const VISUAL_EFFECT_TOOL: &str = "visual_effect_section";

const PARTICLES_TOOL: &str = "particles_section";
const ANIMATOR_TOOL: &str = "animator_section";
const PREFAB_TOOL: &str = "prefab_section";
const BOX_COLLIDER_TOOL: &str = "box_collider_section";
const SPHERE_COLLIDER_TOOL: &str = "sphere_collider_section";
const CAPSULE_COLLIDER_TOOL: &str = "capsule_collider_section";
const MESH_COLLIDER_TOOL: &str = "mesh_collider_section";
const TERRAIN_COLLIDER_TOOL: &str = "terrain_collider_section";
const CHARACTER_CONTROLLER_TOOL: &str = "character_controller_section";
const ARTICULATION_TOOL: &str = "articulation_body_section";
const CONSTANT_FORCE_TOOL: &str = "constant_force_section";
const FIXED_JOINT_TOOL: &str = "fixed_joint_section";
const HINGE_JOINT_TOOL: &str = "hinge_joint_section";
const SPRING_JOINT_TOOL: &str = "spring_joint_section";
const CHARACTER_JOINT_TOOL: &str = "character_joint_section";
const CONFIGURABLE_JOINT_TOOL: &str = "configurable_joint_section";
const WHEEL_TOOL: &str = "wheel_collider_section";
const CLOTH_TOOL: &str = "cloth_section";
const RIGIDBODY_TOOL: &str = "rigidbody_section";
const SCRIPT_TOOL: &str = "script_section";
const MATERIAL_TOOL: &str = "material_section";
const ASSET_TOOL: &str = "asset_section";
const CONSOLE_TOOL: &str = "console_view";
const CATALOG_TOOL: &str = "object_catalog_view";

pub(crate) const TOOL_ROLES: [ToolRole; 112] = [
    ToolRole {
        role: HIERARCHY_TOOL,
        title: "Иерархия",
        panel: "hierarchy",
        context: "project_session.nodes",
        kind: ToolKind::Tab,
    },
    ToolRole {
        role: INSPECTOR_TOOL,
        title: "Инспектор",
        panel: "inspector",
        context: "project_session.inspect",
        kind: ToolKind::Tab,
    },
    ToolRole {
        role: EXPLORER_TOOL,
        title: "Проект",
        panel: "explorer",
        context: "project_session.files",
        kind: ToolKind::Tab,
    },
    ToolRole {
        role: CONSOLE_TOOL,
        title: "Консоль",
        panel: "console",
        context: "project_session.console",
        kind: ToolKind::Tab,
    },
    ToolRole {
        role: CATALOG_TOOL,
        title: "Добавить объект",
        panel: "catalog",
        context: "project_session.add_object_target",
        kind: ToolKind::Catalog,
    },
    ToolRole {
        role: PREFAB_TOOL,
        title: "Инспектор · Префаб",
        panel: "section",
        context: "project_session.prefab",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CAMERA_TOOL,
        title: "Инспектор · Камера",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LIGHT_TOOL,
        title: "Инспектор · Свет",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: AUDIO_TOOL,
        title: "Инспектор · Звук",
        panel: "section",
        context: "project_session.audio",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: AUDIO_EFFECTS_TOOL,
        title: "Инспектор · Аудиокомпоненты",
        panel: "section",
        context: "project_session.audio_effects",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: HALO_TOOL,
        title: "Инспектор · Halo",
        panel: "section",
        context: "project_session.halo",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LENS_FLARE_TOOL,
        title: "Инспектор · Lens Flare",
        panel: "section",
        context: "project_session.lens_flare",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LINE_TOOL,
        title: "Инспектор · Line Renderer",
        panel: "section",
        context: "project_session.line_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: TRAIL_TOOL,
        title: "Инспектор · Trail Renderer",
        panel: "section",
        context: "project_session.trail_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: PROJECTOR_TOOL,
        title: "Инспектор · Projector",
        panel: "section",
        context: "project_session.projector",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: VISUAL_EFFECT_TOOL,
        title: "Инспектор · Visual Effect",
        panel: "section",
        context: "project_session.visual_effect",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: EVENT_SYSTEM_TOOL,
        title: "Инспектор · Event System",
        panel: "section",
        context: "project_session.event_system",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: INPUT_MODULE_TOOL,
        title: "Инспектор · Standalone Input Module",
        panel: "section",
        context: "project_session.standalone_input_module",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: PHYSICS_RAYCASTER_TOOL,
        title: "Инспектор · Physics Raycaster",
        panel: "section",
        context: "project_session.physics_raycaster",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: GRAPHIC_RAYCASTER_TOOL,
        title: "Инспектор · Graphic Raycaster",
        panel: "section",
        context: "project_session.graphic_raycaster",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: EVENT_TRIGGER_TOOL,
        title: "Инспектор · Event Trigger",
        panel: "section",
        context: "project_session.event_trigger",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: PLAYER_INPUT_TOOL,
        title: "Инспектор · Player Input",
        panel: "section",
        context: "project_session.player_input",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: PLAYER_MANAGER_TOOL,
        title: "Инспектор · Player Input Manager",
        panel: "section",
        context: "project_session.player_input_manager",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: RECT_TRANSFORM_TOOL,
        title: "Инспектор · Rect Transform",
        panel: "section",
        context: "project_session.rect_transform",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CANVAS_TOOL,
        title: "Инспектор · Canvas",
        panel: "section",
        context: "project_session.canvas",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CANVAS_SCALER_TOOL,
        title: "Инспектор · Canvas Scaler",
        panel: "section",
        context: "project_session.canvas_scaler",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CANVAS_GROUP_TOOL,
        title: "Инспектор · Canvas Group",
        panel: "section",
        context: "project_session.canvas_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: HORIZONTAL_GROUP_TOOL,
        title: "Инспектор · Horizontal Layout Group",
        panel: "section",
        context: "project_session.horizontal_layout_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: VERTICAL_GROUP_TOOL,
        title: "Инспектор · Vertical Layout Group",
        panel: "section",
        context: "project_session.vertical_layout_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: GRID_GROUP_TOOL,
        title: "Инспектор · Grid Layout Group",
        panel: "section",
        context: "project_session.grid_layout_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LAYOUT_ELEMENT_TOOL,
        title: "Инспектор · Layout Element",
        panel: "section",
        context: "project_session.layout_element",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CONTENT_FITTER_TOOL,
        title: "Инспектор · Content Size Fitter",
        panel: "section",
        context: "project_session.content_size_fitter",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: ASPECT_FITTER_TOOL,
        title: "Инспектор · Aspect Ratio Fitter",
        panel: "section",
        context: "project_session.aspect_ratio_fitter",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_IMAGE_TOOL,
        title: "Инспектор · Image",
        panel: "section",
        context: "project_session.image",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_RAW_IMAGE_TOOL,
        title: "Инспектор · Raw Image",
        panel: "section",
        context: "project_session.raw_image",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_TEXT_TOOL,
        title: "Инспектор · Text",
        panel: "section",
        context: "project_session.text",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_MASK_TOOL,
        title: "Инспектор · Mask",
        panel: "section",
        context: "project_session.mask",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_RECT_MASK_TOOL,
        title: "Инспектор · Rect Mask 2D",
        panel: "section",
        context: "project_session.rect_mask_2d",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_OUTLINE_TOOL,
        title: "Инспектор · Outline",
        panel: "section",
        context: "project_session.outline",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_SHADOW_TOOL,
        title: "Инспектор · Shadow",
        panel: "section",
        context: "project_session.shadow",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_POSITION_UV1_TOOL,
        title: "Инспектор · Position As UV1",
        panel: "section",
        context: "project_session.position_as_uv1",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_SELECTABLE_TOOL,
        title: "Инспектор · Selectable",
        panel: "section",
        context: "project_session.selectable",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_BUTTON_TOOL,
        title: "Инспектор · Button",
        panel: "section",
        context: "project_session.button",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_TOGGLE_TOOL,
        title: "Инспектор · Toggle",
        panel: "section",
        context: "project_session.toggle",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_TOGGLE_GROUP_TOOL,
        title: "Инспектор · Toggle Group",
        panel: "section",
        context: "project_session.toggle_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_SLIDER_TOOL,
        title: "Инспектор · Slider",
        panel: "section",
        context: "project_session.slider",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_SCROLLBAR_TOOL,
        title: "Инспектор · Scrollbar",
        panel: "section",
        context: "project_session.scrollbar",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_SCROLL_RECT_TOOL,
        title: "Инспектор · Scroll Rect",
        panel: "section",
        context: "project_session.scroll_rect",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_DROPDOWN_TOOL,
        title: "Инспектор · Dropdown",
        panel: "section",
        context: "project_session.dropdown",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_INPUT_FIELD_TOOL,
        title: "Инспектор · Input Field",
        panel: "section",
        context: "project_session.input_field",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: MESH_FILTER_TOOL,
        title: "Инспектор · Mesh Filter",
        panel: "section",
        context: "project_session.mesh_filter",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: MESH_RENDERER_TOOL,
        title: "Инспектор · Mesh Renderer",
        panel: "section",
        context: "project_session.mesh_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SKINNED_RENDERER_TOOL,
        title: "Инспектор · Skinned Mesh Renderer",
        panel: "section",
        context: "project_session.skinned_mesh_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: NAV_AGENT_TOOL,
        title: "Инспектор · NavMesh Agent",
        panel: "section",
        context: "project_session.nav_mesh_agent",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: NAV_OBSTACLE_TOOL,
        title: "Инспектор · NavMesh Obstacle",
        panel: "section",
        context: "project_session.nav_mesh_obstacle",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: OFF_MESH_LINK_TOOL,
        title: "Инспектор · Off Mesh Link",
        panel: "section",
        context: "project_session.off_mesh_link",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: AIM_TOOL,
        title: "Инспектор · Aim Constraint",
        panel: "section",
        context: "project_session.aim_constraint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LOOK_AT_TOOL,
        title: "Инспектор · Look At Constraint",
        panel: "section",
        context: "project_session.look_at_constraint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: PARENT_CONSTRAINT_TOOL,
        title: "Инспектор · Parent Constraint",
        panel: "section",
        context: "project_session.parent_constraint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: POSITION_CONSTRAINT_TOOL,
        title: "Инспектор · Position Constraint",
        panel: "section",
        context: "project_session.position_constraint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: ROTATION_CONSTRAINT_TOOL,
        title: "Инспектор · Rotation Constraint",
        panel: "section",
        context: "project_session.rotation_constraint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SCALE_CONSTRAINT_TOOL,
        title: "Инспектор · Scale Constraint",
        panel: "section",
        context: "project_session.scale_constraint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: ANIMATION_TOOL,
        title: "Инспектор · Animation",
        panel: "section",
        context: "project_session.animation",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: BILLBOARD_TOOL,
        title: "Инспектор · Billboard Renderer",
        panel: "section",
        context: "project_session.billboard_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: TILEMAP_TOOL,
        title: "Инспектор · Tilemap",
        panel: "section",
        context: "project_session.tilemap",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: TILEMAP_RENDERER_TOOL,
        title: "Инспектор · Tilemap Renderer",
        panel: "section",
        context: "project_session.tilemap_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: VIDEO_PLAYER_TOOL,
        title: "Инспектор · Video Player",
        panel: "section",
        context: "project_session.video_player",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: DIRECTOR_TOOL,
        title: "Инспектор · Playable Director",
        panel: "section",
        context: "project_session.playable_director",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: UI_DOCUMENT_TOOL,
        title: "Инспектор · UI Document",
        panel: "section",
        context: "project_session.ui_document",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: FLARE_LAYER_TOOL,
        title: "Инспектор · Flare Layer",
        panel: "section",
        context: "project_session.flare_layer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LOD_GROUP_TOOL,
        title: "Инспектор · LOD Group",
        panel: "section",
        context: "project_session.lod_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LIGHT_ANCHOR_TOOL,
        title: "Инспектор · Light Anchor",
        panel: "section",
        context: "project_session.light_anchor",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: LIGHT_PROBE_GROUP_TOOL,
        title: "Инспектор · Light Probe Group",
        panel: "section",
        context: "project_session.light_probe_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: PROXY_VOLUME_TOOL,
        title: "Инспектор · Light Probe Proxy Volume",
        panel: "section",
        context: "project_session.light_probe_proxy_volume",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: OCCLUSION_AREA_TOOL,
        title: "Инспектор · Occlusion Area",
        panel: "section",
        context: "project_session.occlusion_area",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: OCCLUSION_PORTAL_TOOL,
        title: "Инспектор · Occlusion Portal",
        panel: "section",
        context: "project_session.occlusion_portal",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: REFLECTION_PROBE_TOOL,
        title: "Инспектор · Reflection Probe",
        panel: "section",
        context: "project_session.reflection_probe",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SKYBOX_TOOL,
        title: "Инспектор · Skybox",
        panel: "section",
        context: "project_session.skybox",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SORTING_GROUP_TOOL,
        title: "Инспектор · Sorting Group",
        panel: "section",
        context: "project_session.sorting_group",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SPRITE_RENDERER_TOOL,
        title: "Инспектор · Sprite Renderer",
        panel: "section",
        context: "project_session.sprite_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: STREAMING_CONTROLLER_TOOL,
        title: "Инспектор · Streaming Controller",
        panel: "section",
        context: "project_session.streaming_controller",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: DECAL_PROJECTOR_TOOL,
        title: "Инспектор · URP Decal Projector",
        panel: "section",
        context: "project_session.decal_projector",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CANVAS_RENDERER_TOOL,
        title: "Инспектор · Canvas Renderer",
        panel: "section",
        context: "project_session.canvas_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: TEXT_MESH_TOOL,
        title: "Инспектор · Text Mesh",
        panel: "section",
        context: "project_session.text_mesh",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SPRITE_SHAPE_TOOL,
        title: "Инспектор · Sprite Shape Renderer",
        panel: "section",
        context: "project_session.sprite_shape_renderer",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SPRITE_MASK_TOOL,
        title: "Инспектор · Sprite Mask",
        panel: "section",
        context: "project_session.sprite_mask",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: FORCE_FIELD_TOOL,
        title: "Инспектор · Particle System Force Field",
        panel: "section",
        context: "project_session.particle_system_force_field",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: WIND_ZONE_TOOL,
        title: "Инспектор · Wind Zone",
        panel: "section",
        context: "project_session.wind_zone",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: GRID_TOOL,
        title: "Инспектор · Grid",
        panel: "section",
        context: "project_session.grid",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: VOLUME_TOOL,
        title: "Инспектор · Volume",
        panel: "section",
        context: "project_session.volume",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: TERRAIN_TOOL,
        title: "Инспектор · Terrain",
        panel: "section",
        context: "project_session.terrain",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: PARTICLES_TOOL,
        title: "Инспектор · Частицы",
        panel: "section",
        context: "project_session.particles",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: ANIMATOR_TOOL,
        title: "Инспектор · Аниматор",
        panel: "section",
        context: "project_session.animator",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: BOX_COLLIDER_TOOL,
        title: "Инспектор · Box Collider",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SPHERE_COLLIDER_TOOL,
        title: "Инспектор · Sphere Collider",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CAPSULE_COLLIDER_TOOL,
        title: "Инспектор · Capsule Collider",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: MESH_COLLIDER_TOOL,
        title: "Инспектор · Mesh Collider",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: TERRAIN_COLLIDER_TOOL,
        title: "Инспектор · Terrain Collider",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CHARACTER_CONTROLLER_TOOL,
        title: "Инспектор · Character Controller",
        panel: "section",
        context: "project_session.character_controller",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: ARTICULATION_TOOL,
        title: "Инспектор · Articulation Body",
        panel: "section",
        context: "project_session.articulation_body",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CONSTANT_FORCE_TOOL,
        title: "Инспектор · Constant Force",
        panel: "section",
        context: "project_session.constant_force",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: FIXED_JOINT_TOOL,
        title: "Инспектор · Fixed Joint",
        panel: "section",
        context: "project_session.fixed_joint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: HINGE_JOINT_TOOL,
        title: "Инспектор · Hinge Joint",
        panel: "section",
        context: "project_session.hinge_joint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SPRING_JOINT_TOOL,
        title: "Инспектор · Spring Joint",
        panel: "section",
        context: "project_session.spring_joint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CHARACTER_JOINT_TOOL,
        title: "Инспектор · Character Joint",
        panel: "section",
        context: "project_session.character_joint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CONFIGURABLE_JOINT_TOOL,
        title: "Инспектор · Configurable Joint",
        panel: "section",
        context: "project_session.configurable_joint",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: WHEEL_TOOL,
        title: "Инспектор · Wheel Collider",
        panel: "section",
        context: "project_session.wheel_collider",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: CLOTH_TOOL,
        title: "Инспектор · Cloth",
        panel: "section",
        context: "project_session.cloth",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: RIGIDBODY_TOOL,
        title: "Инспектор · Rigidbody",
        panel: "section",
        context: "project_session.object",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: SCRIPT_TOOL,
        title: "Инспектор · Скрипт",
        panel: "section",
        context: "project_session.script",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: MATERIAL_TOOL,
        title: "Инспектор · Материал",
        panel: "section",
        context: "project_session.material",
        kind: ToolKind::Section,
    },
    ToolRole {
        role: ASSET_TOOL,
        title: "Инспектор · Ассет",
        panel: "section",
        context: "project_session.asset",
        kind: ToolKind::FileSection,
    },
];

fn tool(role: &str) -> Option<&'static ToolRole> {
    TOOL_ROLES.iter().find(|tool| tool.role == role)
}

struct ActiveTool {
    provider: String,
    /// Object the tree was rendered for (sections).
    subject: Option<u32>,
    tree: SharedTree,
}

/// A rendered tree, or why there is none. Drawn every frame, so it is
/// shared instead of copied.
type SharedTree = std::result::Result<Rc<Ui>, String>;

#[derive(Default)]
struct ToolState {
    active: BTreeMap<&'static str, ActiveTool>,
    /// Sections of the selected object's further components (its second
    /// collider, third sound…), drawn after the first of their role.
    repeated: Vec<(&'static str, ActiveTool)>,
    /// Active provider id per tool role, whether or not it drew this frame.
    providers: BTreeMap<&'static str, String>,
    events: Vec<Event>,
    /// Menu entries of active plugins, by plugin namespace.
    menus: Vec<(String, axiom_wasm::MenuEntry)>,
    /// Menu actions to run: (namespace, action).
    /// (namespace, action, pasted text) of menu entries run this frame.
    menu_actions: Vec<(String, String, Option<String>)>,
    /// Text a menu action put on the clipboard, copied next frame.
    clipboard_out: Option<String>,
    /// Extension panels shown in their own OS window (not in «Окно»).
    windows: std::collections::BTreeSet<u16>,
    /// Window panels a menu item asked to open this frame.
    window_requests: Vec<u16>,
    /// Extension panels that can be opened as tabs: tab id → (key, title).
    panels: BTreeMap<u16, (PanelKey, String)>,
    /// Trees of the panel tabs open this frame.
    panel_trees: BTreeMap<u16, SharedTree>,
}

thread_local! {
    // Whether the pointer was held while a plugin panel was drawn.
    static POINTER_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Stable small ids for extension panel tabs (dock tabs are Copy).
    static PANEL_IDS: RefCell<Vec<PanelKey>> = const { RefCell::new(Vec::new()) };
}

/// The dock tab id of an extension panel.
pub(crate) fn panel_tab_id(key: &PanelKey) -> u16 {
    PANEL_IDS.with(|ids| {
        let mut ids = ids.borrow_mut();
        match ids.iter().position(|known| known == key) {
            Some(index) => index as u16,
            None => {
                ids.push(key.clone());
                (ids.len() - 1) as u16
            }
        }
    })
}

/// Title of an extension panel tab.
pub(crate) fn panel_tab_title(id: u16) -> String {
    let shared = tools();
    let state = shared.borrow();
    match state.panels.get(&id) {
        Some((_, title)) => crate::i18n::t(title),
        None => PANEL_IDS
            .with(|ids| ids.borrow().get(id as usize).map(|key| key.id.clone()))
            .unwrap_or_else(|| t("Панель")),
    }
}

/// Extension panels of active plugins, as (tab id, title).
pub(crate) fn plugin_panels() -> Vec<(u16, String)> {
    let shared = tools();
    let state = shared.borrow();
    state
        .panels
        .iter()
        .filter(|(id, _)| !state.windows.contains(id))
        .map(|(id, (_, title))| (*id, title.clone()))
        .collect()
}

/// The tab of the Animation window, while its plugin is there.
pub(crate) fn animation_tab() -> Option<u16> {
    tab_of("animation_window", "animation")
}

/// The tab of the Animator window.
pub(crate) fn controller_tab() -> Option<u16> {
    tab_of("animator_graph", "graph")
}

fn tab_of(plugin: &str, panel: &str) -> Option<u16> {
    let shared = tools();
    let state = shared.borrow();
    let mut panels = state.panels.iter();
    let own = |key: &PanelKey| key.namespace == plugin && key.id == panel;
    panels.find(|(_, (key, _))| own(key)).map(|(id, _)| *id)
}

/// Whether an extension panel lives in its own OS window.
pub(crate) fn is_window_panel(id: u16) -> bool {
    tools().borrow().windows.contains(&id)
}

/// Window panels that menu items asked to open.
pub(crate) fn take_window_requests() -> Vec<u16> {
    std::mem::take(&mut tools().borrow_mut().window_requests)
}

/// Run a plugin menu item: open its window panel or queue its action.
fn activate(namespace: &str, entry: &axiom_wasm::MenuEntry, pasted: Option<String>) {
    match &entry.opens {
        Some(panel) => {
            let id = panel_tab_id(&PanelKey {
                namespace: namespace.to_owned(),
                id: panel.clone(),
            });
            tools().borrow_mut().window_requests.push(id);
        }
        None => queue_menu_action(namespace, &entry.action, pasted),
    }
}

/// An extension panel in a dock tab or its own window.
pub(crate) fn panel_tab(ui: &mut egui::Ui, id: u16) {
    let (key, tree) = {
        let shared = tools();
        let state = shared.borrow();
        let key = state.panels.get(&id).map(|(key, _)| key.clone());
        (key, state.panel_trees.get(&id).cloned())
    };
    let (Some(key), Some(tree)) = (key, tree) else {
        ui.weak(t("Плагин этой панели не активен."));
        return;
    };
    let mut events = Vec::new();
    match &tree {
        Ok(tree) if fills(tree) => render(ui, tree, &key, &mut events, 0),
        Ok(tree) => scroll(ui, |ui| render(ui, tree, &key, &mut events, 0)),
        // An extension's namespace is its id.
        Err(error) => broken_panel(ui, error, Some(&key.namespace), &mut events),
    }
    tools().borrow_mut().events.extend(events);
}

/// Menu entries plugins add to the editor menu `menu`.
pub(crate) fn plugin_menu_entries(menu: &str) -> Vec<(String, axiom_wasm::MenuEntry)> {
    let shared = tools();
    let state = shared.borrow();
    let mut entries: Vec<_> = state
        .menus
        .iter()
        .filter(|(_, entry)| entry.menu == menu)
        .cloned()
        .collect();
    // Stable: equal orders keep the plugin order.
    entries.sort_by_key(|(_, entry)| entry.order);
    entries
}

/// Top-level menus that only plugins add, in order of appearance.
/// Menu entries in `"Компонент/<group>"` add components from the
/// Inspector's Add Component menu instead of a menu bar menu.
pub(crate) const COMPONENT_MENU: &str = "Компонент/";

/// Plugin entries of the Add Component menu: (plugin, entry, group).
pub(crate) fn component_entries() -> Vec<(String, axiom_wasm::MenuEntry, String)> {
    let shared = tools();
    let state = shared.borrow();
    state
        .menus
        .iter()
        .filter_map(|(namespace, entry)| {
            let group = entry.menu.strip_prefix(COMPONENT_MENU)?;
            Some((namespace.clone(), entry.clone(), group.to_owned()))
        })
        .collect()
}

/// Run a plugin entry of the Add Component menu.
pub(crate) fn run_component_entry(namespace: &str, entry: &axiom_wasm::MenuEntry) {
    activate(namespace, entry, None);
}

pub(crate) fn plugin_menu_names(builtin: &[&str]) -> Vec<String> {
    let shared = tools();
    let state = shared.borrow();
    let mut names: Vec<String> = Vec::new();
    for (_, entry) in &state.menus {
        if entry.menu.starts_with(COMPONENT_MENU) {
            continue;
        }
        if !builtin.contains(&entry.menu.as_str()) && !names.contains(&entry.menu) {
            names.push(entry.menu.clone());
        }
    }
    names
}

/// Object context menu entries from plugins.
pub(crate) fn plugin_context_entries() -> Vec<(String, axiom_wasm::MenuEntry)> {
    let shared = tools();
    let state = shared.borrow();
    state
        .menus
        .iter()
        .filter(|(_, entry)| entry.context)
        .cloned()
        .collect()
}

#[cfg(test)]
pub(crate) fn run_menu_action(namespace: &str, action: &str) {
    queue_menu_action(namespace, action, None);
}

fn queue_menu_action(namespace: &str, action: &str, pasted: Option<String>) {
    tools()
        .borrow_mut()
        .menu_actions
        .push((namespace.to_owned(), action.to_owned(), pasted));
}

/// Largest text a menu action may put on the system clipboard.
const CLIPBOARD_LIMIT: usize = 4 << 20;

/// Draw plugin entries as menu buttons.
pub(crate) fn menu_buttons(ui: &mut egui::Ui, entries: &[(String, axiom_wasm::MenuEntry)]) {
    for (namespace, entry) in entries {
        let mut button = egui::Button::new(t(&entry.label));
        if let Some(shortcut) = &entry.shortcut {
            button = button.shortcut_text(shortcut);
        }
        if ui.add(button).clicked() {
            activate(namespace, entry, None);
            ui.close_menu();
        }
    }
}

/// A parsed menu shortcut such as "Ctrl+Shift+D".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shortcut {
    modifiers: egui::Modifiers,
    key: egui::Key,
}

pub(crate) fn parse_shortcut(text: &str) -> Option<Shortcut> {
    let mut modifiers = egui::Modifiers::NONE;
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" | "command" => modifiers |= egui::Modifiers::COMMAND,
            "shift" => modifiers |= egui::Modifiers::SHIFT,
            "alt" => modifiers |= egui::Modifiers::ALT,
            "del" => key = Some(egui::Key::Delete),
            _ if key.is_none() => key = Some(egui::Key::from_name(part)?),
            _ => return None,
        }
    }
    Some(Shortcut {
        modifiers,
        key: key?,
    })
}

/// Run plugin menu shortcuts pressed in `ctx` (not while typing).
/// egui turns Ctrl+C / Ctrl+X / Ctrl+V into clipboard events.
pub(crate) fn menu_shortcuts(ctx: &egui::Context) {
    if let Some(text) = tools().borrow_mut().clipboard_out.take() {
        ctx.copy_text(text);
    }
    let entries: Vec<(String, axiom_wasm::MenuEntry)> = tools().borrow().menus.clone();
    for (namespace, entry) in entries {
        let Some(shortcut) = entry.shortcut.as_deref().and_then(parse_shortcut) else {
            continue;
        };
        // The windowing layer turns Ctrl+C/X/V (with or without Shift)
        // into clipboard events instead of key presses.
        let clipboard = shortcut.modifiers.command && !shortcut.modifiers.alt;
        let mut pasted = None;
        let pressed = ctx.input_mut(|input| {
            fn copy(event: &egui::Event) -> bool {
                matches!(event, egui::Event::Copy)
            }
            fn cut(event: &egui::Event) -> bool {
                matches!(event, egui::Event::Cut)
            }
            fn paste(event: &egui::Event) -> bool {
                matches!(event, egui::Event::Paste(_))
            }
            let event: Option<fn(&egui::Event) -> bool> = match shortcut.key {
                egui::Key::C if clipboard => Some(copy),
                egui::Key::X if clipboard => Some(cut),
                egui::Key::V if clipboard => Some(paste),
                _ => None,
            };
            if let Some(matches) =
                event.filter(|_| input.modifiers.shift == shortcut.modifiers.shift)
            {
                let before = input.events.len();
                input.events.retain(|event| {
                    if !matches(event) {
                        return true;
                    }
                    if let egui::Event::Paste(text) = event {
                        pasted = Some(text.clone());
                    }
                    false
                });
                if input.events.len() != before {
                    return true;
                }
            }
            input.consume_shortcut(&egui::KeyboardShortcut::new(
                shortcut.modifiers,
                shortcut.key,
            ))
        });
        if pressed {
            activate(&namespace, &entry, pasted);
            ctx.request_repaint();
        }
    }
}

thread_local! {
    // The editor UI runs on one thread; the dock draws tool tabs through
    // plain functions, so the active tool trees live here.
    static TOOLS: Rc<RefCell<ToolState>> = Rc::default();
}

fn tools() -> Rc<RefCell<ToolState>> {
    TOOLS.with(Rc::clone)
}

/// Draw the WASM provider of `role`; false means the native view draws.
fn draw_tool(ui: &mut egui::Ui, role: &'static str, subject: Option<u32>) -> bool {
    // Clone the tree so slots can draw other tools while this one renders.
    let tree = {
        let shared = tools();
        let state = shared.borrow();
        let Some(provider) = state.active.get(role) else {
            return false;
        };
        if provider.subject != subject {
            return false;
        }
        // An object without this component: draw nothing, not even the
        // spacing an empty widget would add between its neighbours.
        if matches!(provider.tree.as_deref(), Ok(Ui::Column { children }) if children.is_empty()) {
            return true;
        }
        provider
            .tree
            .clone()
            .map_err(|error| format!("{}: {error}", provider.provider))
    };
    draw_tree(ui, role, None, tree);
    true
}

/// Draw a tool's tree; `subject` tells a further component's section apart
/// from the first one's.
fn draw_tree(ui: &mut egui::Ui, role: &'static str, subject: Option<u32>, tree: SharedTree) {
    if matches!(tree.as_deref(), Ok(Ui::Column { children }) if children.is_empty()) {
        return;
    }
    let key = PanelKey {
        namespace: role.into(),
        id: tool(role).map_or("", |tool| tool.panel).into(),
    };
    let mut events = Vec::new();
    // Sections share one Inspector column: widget ids are kept apart per
    // role, so two plugins may use the same action names.
    ui.push_id(("wasm_tool", role, subject), |ui| match &tree {
        Ok(tree) => render(ui, tree, &key, &mut events, 0),
        Err(error) => {
            let provider = tools().borrow().providers.get(role).cloned();
            broken_panel(ui, error, provider.as_deref(), &mut events);
        }
    });
    tools().borrow_mut().events.extend(events);
}

/// In the place of a panel whose plugin failed: why, and a new start. The
/// rest of the editor goes on.
fn broken_panel(ui: &mut egui::Ui, error: &str, plugin: Option<&str>, events: &mut Vec<Event>) {
    ui.add(
        egui::Label::new(egui::RichText::new(t(error)).color(ui.visuals().error_fg_color)).wrap(),
    );
    let Some(plugin) = plugin else {
        return;
    };
    ui.small(t("Остальной редактор работает, сцену можно сохранить."));
    if ui.button(t("Перезапустить плагин")).clicked() {
        let host = PanelKey {
            namespace: PLUGIN_COMMANDS.into(),
            id: String::new(),
        };
        push(events, &host, "restart", json!({ "id": plugin }));
    }
}

fn missing(ui: &mut egui::Ui, role: &str) {
    ui.weak(t(&format!(
        "Нет WASM-плагина роли {role}. Установите его в папку plugins и разрешите в «Файл › Настройки › Плагины»."
    )));
}

fn scroll(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::both()
        .drag_to_scroll(false)
        .auto_shrink([false, false])
        .show(ui, add);
}

/// Trees that manage their own scrolling (split panes, asset grids) fill
/// the tab instead of sitting in a scroll area.
fn fills(tree: &Ui) -> bool {
    match tree {
        Ui::Split { .. } | Ui::Assets(_) => true,
        // A tree with a search field or a header row scrolls its rows
        // itself, so those stay on top.
        Ui::Tree(tree) => tree.header.is_some() || tree.filter.is_some(),
        Ui::Column { children } => children.iter().any(fills),
        _ => false,
    }
}

fn tool_fills(role: &str) -> bool {
    let shared = tools();
    let state = shared.borrow();
    state
        .active
        .get(role)
        .and_then(|active| active.tree.as_deref().ok())
        .is_some_and(fills)
}

/// A tab showing one tool role.
fn tool_tab(ui: &mut egui::Ui, role: &'static str) {
    if tool_fills(role) {
        draw_tool(ui, role, None);
        return;
    }
    scroll(ui, |ui| {
        if !draw_tool(ui, role, None) {
            missing(ui, role);
        }
    });
}

/// The Add Object window's content from its WASM provider; false means
/// the native catalog draws.
pub(crate) fn catalog_view(ui: &mut egui::Ui) -> bool {
    draw_tool(ui, CATALOG_TOOL, None)
}

/// Whether a WASM provider draws the Add Object window this frame.
pub(crate) fn catalog_active() -> bool {
    tools().borrow().active.contains_key(CATALOG_TOOL)
}

/// The Hierarchy tab.
pub(crate) fn hierarchy_tab(ui: &mut egui::Ui) {
    tool_tab(ui, HIERARCHY_TOOL);
}

/// The Project Explorer tab.
pub(crate) fn explorer_tab(ui: &mut egui::Ui) {
    tool_tab(ui, EXPLORER_TOOL);
}

/// The Console tab.
pub(crate) fn console_tab(ui: &mut egui::Ui) {
    tool_tab(ui, CONSOLE_TOOL);
}

/// The Inspector tab: the `inspector_view` provider, then each section
/// provider for the selected object.
pub(crate) fn inspector_tab(ui: &mut egui::Ui) {
    // Vertical only: rows fill the panel width instead of growing it.
    egui::ScrollArea::vertical()
        .drag_to_scroll(false)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            let placed = {
                let shared = tools();
                let state = shared.borrow();
                state
                    .active
                    .get(INSPECTOR_TOOL)
                    .and_then(|active| active.tree.as_deref().ok())
                    .is_some_and(|tree| has_slot(tree, COMPONENTS_SLOT))
            };
            if !draw_tool(ui, INSPECTOR_TOOL, None) {
                missing(ui, INSPECTOR_TOOL);
            }
            // Inspectors without the slot get the sections below them.
            if !placed {
                draw_sections(ui);
            }
        });
}

/// Component sections of the selected object, in order.
fn draw_sections(ui: &mut egui::Ui) {
    let sections: Vec<(&'static str, Option<u32>)> = {
        let shared = tools();
        let state = shared.borrow();
        SECTIONS
            .iter()
            .filter_map(|role| state.active.get(role).map(|active| (*role, active.subject)))
            .collect()
    };
    for (role, subject) in sections {
        draw_tool(ui, role, subject);
        let repeated: Vec<_> = tools()
            .borrow()
            .repeated
            .iter()
            .filter(|(known, _)| *known == role)
            .map(|(_, tool)| (tool.subject, tool.tree.clone()))
            .collect();
        for (subject, tree) in repeated {
            draw_tree(ui, role, subject, tree);
        }
    }
}

/// Whether a role's section edits components of this kind.
fn repeated_in(component: axiom_project::Repeatable, role: &str) -> bool {
    use axiom_project::Repeatable as R;
    let section = |name: &str| role.strip_suffix("_section") == Some(name);
    match component {
        R::Collider => [
            BOX_COLLIDER_TOOL,
            SPHERE_COLLIDER_TOOL,
            CAPSULE_COLLIDER_TOOL,
            MESH_COLLIDER_TOOL,
        ]
        .contains(&role),
        R::Audio => role == AUDIO_TOOL,
        R::Particles => role == PARTICLES_TOOL,
        R::Light => role == LIGHT_TOOL,
        R::Effect(kind) => section(kind.name()),
        R::Physics(kind) => section(kind.name()),
        R::Constraint(kind) => section(kind.name()),
        R::Navigation(kind) => section(kind.name()),
        R::Ui(kind) => section(kind.name()),
    }
}

/// Sections remember by component id whether they are folded: a further
/// component gets its own, also when its plugin uses one id for all.
fn number_components(tree: &mut Ui, node: u32) {
    match tree {
        Ui::Component { id, .. } => id.push_str(&format!("#{node}")),
        Ui::Column { children } => {
            for child in children {
                number_components(child, node);
            }
        }
        _ => {}
    }
}

const SECTIONS: [&str; 107] = [
    MESH_FILTER_TOOL,
    MESH_RENDERER_TOOL,
    SKINNED_RENDERER_TOOL,
    RECT_TRANSFORM_TOOL,
    CANVAS_TOOL,
    CANVAS_SCALER_TOOL,
    CANVAS_GROUP_TOOL,
    HORIZONTAL_GROUP_TOOL,
    VERTICAL_GROUP_TOOL,
    GRID_GROUP_TOOL,
    LAYOUT_ELEMENT_TOOL,
    CONTENT_FITTER_TOOL,
    ASPECT_FITTER_TOOL,
    UI_IMAGE_TOOL,
    UI_RAW_IMAGE_TOOL,
    UI_TEXT_TOOL,
    UI_MASK_TOOL,
    UI_RECT_MASK_TOOL,
    UI_OUTLINE_TOOL,
    UI_SHADOW_TOOL,
    UI_POSITION_UV1_TOOL,
    UI_SELECTABLE_TOOL,
    UI_BUTTON_TOOL,
    UI_TOGGLE_TOOL,
    UI_TOGGLE_GROUP_TOOL,
    UI_SLIDER_TOOL,
    UI_SCROLLBAR_TOOL,
    UI_SCROLL_RECT_TOOL,
    UI_DROPDOWN_TOOL,
    UI_INPUT_FIELD_TOOL,
    NAV_AGENT_TOOL,
    NAV_OBSTACLE_TOOL,
    OFF_MESH_LINK_TOOL,
    PREFAB_TOOL,
    CAMERA_TOOL,
    LIGHT_TOOL,
    AUDIO_TOOL,
    AUDIO_EFFECTS_TOOL,
    PARTICLES_TOOL,
    HALO_TOOL,
    LENS_FLARE_TOOL,
    LINE_TOOL,
    TRAIL_TOOL,
    PROJECTOR_TOOL,
    VISUAL_EFFECT_TOOL,
    EVENT_SYSTEM_TOOL,
    INPUT_MODULE_TOOL,
    PHYSICS_RAYCASTER_TOOL,
    GRAPHIC_RAYCASTER_TOOL,
    EVENT_TRIGGER_TOOL,
    PLAYER_INPUT_TOOL,
    PLAYER_MANAGER_TOOL,
    ANIMATOR_TOOL,
    AIM_TOOL,
    LOOK_AT_TOOL,
    PARENT_CONSTRAINT_TOOL,
    POSITION_CONSTRAINT_TOOL,
    ROTATION_CONSTRAINT_TOOL,
    SCALE_CONSTRAINT_TOOL,
    ANIMATION_TOOL,
    BILLBOARD_TOOL,
    SPRITE_SHAPE_TOOL,
    SPRITE_MASK_TOOL,
    FORCE_FIELD_TOOL,
    WIND_ZONE_TOOL,
    GRID_TOOL,
    VOLUME_TOOL,
    TERRAIN_TOOL,
    FLARE_LAYER_TOOL,
    LOD_GROUP_TOOL,
    LIGHT_ANCHOR_TOOL,
    LIGHT_PROBE_GROUP_TOOL,
    PROXY_VOLUME_TOOL,
    OCCLUSION_AREA_TOOL,
    OCCLUSION_PORTAL_TOOL,
    REFLECTION_PROBE_TOOL,
    SKYBOX_TOOL,
    SORTING_GROUP_TOOL,
    SPRITE_RENDERER_TOOL,
    STREAMING_CONTROLLER_TOOL,
    DECAL_PROJECTOR_TOOL,
    CANVAS_RENDERER_TOOL,
    TEXT_MESH_TOOL,
    TILEMAP_TOOL,
    TILEMAP_RENDERER_TOOL,
    VIDEO_PLAYER_TOOL,
    DIRECTOR_TOOL,
    UI_DOCUMENT_TOOL,
    BOX_COLLIDER_TOOL,
    SPHERE_COLLIDER_TOOL,
    CAPSULE_COLLIDER_TOOL,
    MESH_COLLIDER_TOOL,
    TERRAIN_COLLIDER_TOOL,
    CHARACTER_CONTROLLER_TOOL,
    RIGIDBODY_TOOL,
    ARTICULATION_TOOL,
    CONSTANT_FORCE_TOOL,
    FIXED_JOINT_TOOL,
    HINGE_JOINT_TOOL,
    SPRING_JOINT_TOOL,
    CHARACTER_JOINT_TOOL,
    CONFIGURABLE_JOINT_TOOL,
    WHEEL_TOOL,
    CLOTH_TOOL,
    SCRIPT_TOOL,
    MATERIAL_TOOL,
    ASSET_TOOL,
];

/// Whether a section is about one component, so that an object without it
/// has nothing to show there (the others decide for themselves).
fn section_by_component(role: &str) -> bool {
    ![PREFAB_TOOL, ASSET_TOOL].contains(&role)
}

/// Whether every selected object has the component a section edits.
fn section_shared(session: &ProjectSession, role: &str, ids: &[u32]) -> bool {
    let project = session.project();
    let all = |has: &dyn Fn(u32) -> bool| ids.iter().all(|&id| has(id));
    match role {
        MESH_FILTER_TOOL => all(&|id| session.mesh_components(id).0),
        MESH_RENDERER_TOOL => all(&|id| session.mesh_components(id).1),
        SKINNED_RENDERER_TOOL => all(&|id| session.mesh_components(id).2),
        NAV_AGENT_TOOL => all(&|id| {
            project
                .navigation
                .has(id, axiom_project::NavComponentKind::NavMeshAgent)
        }),
        NAV_OBSTACLE_TOOL => all(&|id| {
            project
                .navigation
                .has(id, axiom_project::NavComponentKind::NavMeshObstacle)
        }),
        OFF_MESH_LINK_TOOL => all(&|id| {
            project
                .navigation
                .has(id, axiom_project::NavComponentKind::OffMeshLink)
        }),
        CAMERA_TOOL => all(&|id| project.cameras.components.contains_key(&id)),
        LIGHT_TOOL => all(&|id| project.lights.components.contains_key(&id)),
        AUDIO_TOOL => all(&|id| project.audio.components.contains_key(&id)),
        // Each object's own components are shown (the primary one's).
        AUDIO_EFFECTS_TOOL => all(&|id| project.audio_effects.components.contains_key(&id)),
        PARTICLES_TOOL => all(&|id| project.particles.components.contains_key(&id)),
        RECT_TRANSFORM_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::RectTransform)
        }),
        CANVAS_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Canvas)),
        CANVAS_SCALER_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::CanvasScaler)
        }),
        CANVAS_GROUP_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::CanvasGroup)
        }),
        HORIZONTAL_GROUP_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::HorizontalLayoutGroup)
        }),
        VERTICAL_GROUP_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::VerticalLayoutGroup)
        }),
        GRID_GROUP_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::GridLayoutGroup)
        }),
        LAYOUT_ELEMENT_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::LayoutElement)
        }),
        CONTENT_FITTER_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::ContentSizeFitter)
        }),
        ASPECT_FITTER_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::AspectRatioFitter)
        }),
        UI_IMAGE_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Image)),
        UI_RAW_IMAGE_TOOL => {
            all(&|id| project.ui.has(id, axiom_project::UiComponentKind::RawImage))
        }
        UI_TEXT_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Text)),
        UI_MASK_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Mask)),
        UI_RECT_MASK_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::RectMask2d)
        }),
        UI_OUTLINE_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Outline)),
        UI_SHADOW_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Shadow)),
        UI_POSITION_UV1_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::PositionAsUv1)
        }),
        UI_SELECTABLE_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::Selectable)
        }),
        UI_BUTTON_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Button)),
        UI_TOGGLE_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Toggle)),
        UI_TOGGLE_GROUP_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::ToggleGroup)
        }),
        UI_SLIDER_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Slider)),
        UI_SCROLLBAR_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::Scrollbar)
        }),
        UI_SCROLL_RECT_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::ScrollRect)
        }),
        UI_DROPDOWN_TOOL => all(&|id| project.ui.has(id, axiom_project::UiComponentKind::Dropdown)),
        UI_INPUT_FIELD_TOOL => all(&|id| {
            project
                .ui
                .has(id, axiom_project::UiComponentKind::InputField)
        }),
        PLAYER_INPUT_TOOL => all(&|id| {
            project
                .players
                .has(id, axiom_project::PlayerComponentKind::PlayerInput)
        }),
        PLAYER_MANAGER_TOOL => all(&|id| {
            project
                .players
                .has(id, axiom_project::PlayerComponentKind::Manager)
        }),
        EVENT_SYSTEM_TOOL => all(&|id| {
            project
                .events
                .has(id, axiom_project::EventComponentKind::EventSystem)
        }),
        INPUT_MODULE_TOOL => all(&|id| {
            project
                .events
                .has(id, axiom_project::EventComponentKind::InputModule)
        }),
        PHYSICS_RAYCASTER_TOOL => all(&|id| {
            project
                .events
                .has(id, axiom_project::EventComponentKind::PhysicsRaycaster)
        }),
        GRAPHIC_RAYCASTER_TOOL => all(&|id| {
            project
                .events
                .has(id, axiom_project::EventComponentKind::GraphicRaycaster)
        }),
        EVENT_TRIGGER_TOOL => all(&|id| {
            project
                .events
                .has(id, axiom_project::EventComponentKind::Trigger)
        }),
        AIM_TOOL => all(&|id| {
            project
                .constraints
                .has(id, axiom_project::ConstraintKind::Aim)
        }),
        LOOK_AT_TOOL => all(&|id| {
            project
                .constraints
                .has(id, axiom_project::ConstraintKind::LookAt)
        }),
        PARENT_CONSTRAINT_TOOL => all(&|id| {
            project
                .constraints
                .has(id, axiom_project::ConstraintKind::Parent)
        }),
        POSITION_CONSTRAINT_TOOL => all(&|id| {
            project
                .constraints
                .has(id, axiom_project::ConstraintKind::Position)
        }),
        ROTATION_CONSTRAINT_TOOL => all(&|id| {
            project
                .constraints
                .has(id, axiom_project::ConstraintKind::Rotation)
        }),
        SCALE_CONSTRAINT_TOOL => all(&|id| {
            project
                .constraints
                .has(id, axiom_project::ConstraintKind::Scale)
        }),
        ANIMATION_TOOL => all(&|id| project.animators.legacy.contains_key(&id)),
        BILLBOARD_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::Billboard)
        }),
        TILEMAP_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Tilemap)),
        TILEMAP_RENDERER_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::TilemapRenderer)
        }),
        VIDEO_PLAYER_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Video)),
        DIRECTOR_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Director)),
        UI_DOCUMENT_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::UiDocument)
        }),
        FLARE_LAYER_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::FlareLayer)
        }),
        LOD_GROUP_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::LodGroup)),
        LIGHT_ANCHOR_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::LightAnchor)
        }),
        LIGHT_PROBE_GROUP_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::LightProbeGroup)
        }),
        PROXY_VOLUME_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::LightProbeProxyVolume)
        }),
        OCCLUSION_AREA_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::OcclusionArea)
        }),
        OCCLUSION_PORTAL_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::OcclusionPortal)
        }),
        REFLECTION_PROBE_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::ReflectionProbe)
        }),
        SKYBOX_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Skybox)),
        SORTING_GROUP_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::SortingGroup)
        }),
        SPRITE_RENDERER_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::SpriteRenderer)
        }),
        STREAMING_CONTROLLER_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::StreamingController)
        }),
        DECAL_PROJECTOR_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::DecalProjector)
        }),
        CANVAS_RENDERER_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::CanvasRenderer)
        }),
        TEXT_MESH_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::TextMesh)),
        SPRITE_SHAPE_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::SpriteShape)
        }),
        SPRITE_MASK_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::SpriteMask)
        }),
        FORCE_FIELD_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::ForceField)
        }),
        WIND_ZONE_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::WindZone)),
        GRID_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Grid)),
        VOLUME_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Volume)),
        TERRAIN_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Terrain)),
        HALO_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Halo)),
        LENS_FLARE_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::LensFlare)
        }),
        LINE_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Line)),
        TRAIL_TOOL => all(&|id| project.effects.has(id, axiom_project::EffectKind::Trail)),
        PROJECTOR_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::Projector)
        }),
        VISUAL_EFFECT_TOOL => all(&|id| {
            project
                .effects
                .has(id, axiom_project::EffectKind::VisualEffect)
        }),
        ANIMATOR_TOOL => all(&|id| project.animators.components.contains_key(&id)),
        BOX_COLLIDER_TOOL => all(&|id| {
            project
                .collider(id)
                .is_some_and(|spec| spec.shape == axiom_game::ColliderShape::Box)
        }),
        SPHERE_COLLIDER_TOOL => all(&|id| {
            project
                .collider(id)
                .is_some_and(|spec| spec.shape == axiom_game::ColliderShape::Sphere)
        }),
        CAPSULE_COLLIDER_TOOL => all(&|id| {
            project
                .collider(id)
                .is_some_and(|spec| spec.shape == axiom_game::ColliderShape::Capsule)
        }),
        MESH_COLLIDER_TOOL => all(&|id| {
            project
                .collider(id)
                .is_some_and(|spec| spec.shape == axiom_game::ColliderShape::Mesh)
        }),
        TERRAIN_COLLIDER_TOOL => all(&|id| {
            project
                .collider(id)
                .is_some_and(|spec| spec.shape == axiom_game::ColliderShape::Terrain)
        }),
        CHARACTER_CONTROLLER_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::CharacterController)
        }),
        ARTICULATION_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::ArticulationBody)
        }),
        CONSTANT_FORCE_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::ConstantForce)
        }),
        FIXED_JOINT_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::FixedJoint)
        }),
        HINGE_JOINT_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::HingeJoint)
        }),
        SPRING_JOINT_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::SpringJoint)
        }),
        CHARACTER_JOINT_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::CharacterJoint)
        }),
        CONFIGURABLE_JOINT_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::ConfigurableJoint)
        }),
        WHEEL_TOOL => all(&|id| {
            project
                .physics
                .has(id, axiom_project::PhysicsKind::WheelCollider)
        }),
        CLOTH_TOOL => all(&|id| project.physics.has(id, axiom_project::PhysicsKind::Cloth)),
        RIGIDBODY_TOOL => all(&|id| project.collider(id).is_some_and(|spec| spec.dynamic)),
        SCRIPT_TOOL => all(&|id| project.scripts.contains_key(&id)),
        MATERIAL_TOOL => all(&|id| {
            project
                .scene
                .nodes
                .iter()
                .any(|node| node.id == id && node.asset.is_some())
        }),
        // A prefab instance's apply/revert stays per object.
        _ => false,
    }
}

/// Settings note for a native system role.
pub(crate) fn role_note(native: &str) -> Option<String> {
    let reason = match native {
        crate::system_builder::BUILDER_ROLE => "нужен доступ к файлам и процессам",
        crate::system_scene::SCENE_ROLE => "рисует сцену на GPU",
        crate::shell::UI_ROLE => "владеет окном и циклом событий",
        crate::shell::PROJECT_ROLE => "хранит данные проекта",
        _ => return None,
    };
    Some(format!("Системный, только встроенный: {reason}"))
}

#[derive(Default)]
pub(crate) struct WasmPanels {
    plugins: Vec<PluginStatus>,
    available: Vec<(PanelKey, String)>,
    /// An edit group is open for a held-pointer drag in a panel.
    grouping: bool,
    /// Read commands extension panels take as `context`.
    panel_contexts: Vec<(PanelKey, String)>,
    /// Extension panel tabs open in the editor.
    open_tabs: std::collections::BTreeSet<u16>,
    tab_requests: Vec<(u16, bool)>,
    reload_requested: bool,
    dir: Option<PathBuf>,
    config: Option<HostConfig>,
    config_changed: bool,
    config_error: String,
    /// Message for the editor status bar.
    pub status: Option<String>,
    /// Trees as last rendered, by namespace, panel and subject.
    trees: BTreeMap<TreeKey, CachedTree>,
    /// Namespaces whose events ran since the last refresh: rendered at once,
    /// so a dragged slider does not jump back to an old value.
    urgent: std::collections::BTreeSet<String>,
    /// Refreshes so far (the age of cached trees).
    round: u64,
    /// When every panel was last asked, of what, and how soon again if some
    /// of them still show an older tree (see [`WasmPanels::refresh_frame`]).
    asked: Option<(std::time::Instant, SceneStamp, Option<std::time::Duration>)>,
    /// The scene the Hierarchy's tree was made from.
    hierarchy: Option<SceneStamp>,
    /// The last refresh ran out of time.
    cut_short: bool,
    /// What [`WasmHost::revision`] was when the plugins were listed.
    listed: Option<u64>,
}

/// What of the project the panels show at once when it changes.
#[derive(Clone, PartialEq)]
struct SceneStamp {
    revision: (u64, u64),
    saved: bool,
    prefab: Option<crate::shell::PrefabState>,
    path: Option<PathBuf>,
    selection: Vec<u32>,
    file: Option<PathBuf>,
    catalog: bool,
    tabs: std::collections::BTreeSet<u16>,
}

impl SceneStamp {
    /// The same scene, whatever is selected or open.
    fn same_scene(&self, other: &Self) -> bool {
        (self.revision, self.saved, &self.path) == (other.revision, other.saved, &other.path)
    }

    /// The same but for edits of the scene.
    fn same_view(&self, other: &Self) -> bool {
        Self {
            revision: other.revision,
            saved: other.saved,
            ..self.clone()
        } == *other
    }
}

/// Namespace, panel and subject (the object of a section).
type TreeKey = (String, String, Option<u32>);

/// A plugin's tree and what it was made from. Plugins render panels as read
/// commands, without access to the engine: the same context and the same
/// plugin state give the same tree.
struct CachedTree {
    version: u64,
    context: Value,
    tree: SharedTree,
    at: std::time::Instant,
    /// Refresh it was rendered in, and last used in.
    rendered: u64,
    used: u64,
}

/// How often a panel follows a scene that changes every frame (a drag).
const TREE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(80);

/// Namespace of the events that are commands of the project itself.
pub(crate) const PROJECT_COMMANDS: &str = "project_session";
/// And of those that manage plugins.
const PLUGIN_COMMANDS: &str = "wasm";

/// How often panels are asked while the project stays as it is: they also
/// show the running game, the console, files and plugins' own state.
const ASK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(125);

/// How soon panels left out for lack of time are asked again.
const CATCH_UP: std::time::Duration = std::time::Duration::from_millis(30);

/// The scene as the Hierarchy tab gets it: without what most objects lack
/// (null and false) and without the revision, which changes with edits the
/// tab does not show. A large scene is then a third of the text, and a
/// moved object leaves the tab as it is.
fn compact_nodes(context: &mut Value) {
    let Some(context) = context.as_object_mut() else {
        return;
    };
    context.remove("revision");
    let nodes = context.get_mut("nodes").and_then(Value::as_array_mut);
    for node in nodes.into_iter().flatten().filter_map(Value::as_object_mut) {
        node.retain(|_, value| !value.is_null() && *value != false);
    }
}

/// The tree of scene objects of a panel ([`axiom_plugin_sdk::ui::Tree::objects`]).
fn object_tree(ui: &Ui) -> Option<&axiom_plugin_sdk::ui::Tree> {
    match ui {
        Ui::Tree(tree) if tree.objects => Some(tree),
        Ui::Column { children } => children.iter().find_map(object_tree),
        _ => None,
    }
}

fn object_tree_mut(ui: &mut Ui) -> Option<&mut axiom_plugin_sdk::ui::Tree> {
    match ui {
        Ui::Tree(tree) if tree.objects => Some(tree),
        Ui::Column { children } => children.iter_mut().find_map(object_tree_mut),
        _ => None,
    }
}

/// Renders trees within one refresh.
struct Renderer<'a> {
    engine: &'a Engine,
    trees: &'a mut BTreeMap<TreeKey, CachedTree>,
    urgent: &'a std::collections::BTreeSet<String>,
    round: u64,
    start: std::time::Instant,
    budget: Option<std::time::Duration>,
    /// Trees left as they were for the next refresh.
    stale: bool,
    /// Some of them for lack of time.
    cut_short: bool,
    /// A tree was rendered: however long asking takes, each refresh gets
    /// one done.
    worked: bool,
}

impl Renderer<'_> {
    /// The tree of a panel for `context`, or for a moment the one before.
    fn tree(
        &mut self,
        (namespace, panel, subject): (&str, &str, Option<u32>),
        version: u64,
        context: Value,
    ) -> SharedTree {
        let key = (namespace.to_owned(), panel.to_owned(), subject);
        if let Some(cached) = self.trees.get_mut(&key) {
            cached.used = self.round;
            if cached.version == version && cached.context == context {
                return cached.tree.clone();
            }
            // Out of time, or just rendered: a tree a few frames old will
            // do, unless the person is working in this very panel.
            let out_of_time = self
                .budget
                .is_some_and(|budget| self.worked && self.start.elapsed() > budget);
            let late = out_of_time || self.budget.is_some() && cached.at.elapsed() < TREE_INTERVAL;
            if late && !self.urgent.contains(namespace) {
                self.stale = true;
                self.cut_short |= out_of_time;
                return cached.tree.clone();
            }
        }
        self.worked = true;
        let input = json!({"panel": panel, "context": context});
        let tree = self
            .engine
            .observe(&format!("{namespace}.ui_panel"), input)
            .map_err(|error| error.0)
            .and_then(|value| {
                serde_json::from_value::<Ui>(value)
                    .map(Rc::new)
                    .map_err(|error| format!("invalid UI tree: {error}"))
            });
        self.trees.insert(
            key,
            CachedTree {
                version,
                context,
                tree: tree.clone(),
                at: std::time::Instant::now(),
                rendered: self.round,
                used: self.round,
            },
        );
        tree
    }

    /// Fill the rows of a tree that leaves them to the host
    /// ([`axiom_plugin_sdk::ui::Tree::scene`]), with what is selected.
    fn list_scene(
        &mut self,
        (namespace, panel, subject): (&str, &str, Option<u32>),
        session: &ProjectSession,
    ) -> Option<SharedTree> {
        let key = (namespace.to_owned(), panel.to_owned(), subject);
        let cached = self.trees.get_mut(&key)?;
        let ui = cached.tree.as_mut().ok()?;
        object_tree(ui)?.scene.as_ref()?;
        let tree = object_tree_mut(Rc::make_mut(ui))?;
        tree.rows = crate::project_commands::scene_rows(
            session.project(),
            &tree.scene.as_ref()?.collapsed,
            tree.filter.as_deref().unwrap_or_default(),
        );
        tree.selection = session.selection().iter().map(u32::to_string).collect();
        tree.selected = session.selected().map(|id| id.to_string());
        Some(cached.tree.clone())
    }

    /// The tree of a panel whose context is known to be the same.
    fn kept(
        &mut self,
        (namespace, panel, subject): (&str, &str, Option<u32>),
        version: u64,
        selection: &[u32],
        selected: Option<u32>,
    ) -> Option<SharedTree> {
        let key = (namespace.to_owned(), panel.to_owned(), subject);
        let cached = self
            .trees
            .get_mut(&key)
            .filter(|cached| cached.version == version)?;
        // Another selection is another tree, unless the rows are objects
        // whose selection the host shows itself.
        if let Ok(ui) = &mut cached.tree {
            let selection: Vec<String> = selection.iter().map(ToString::to_string).collect();
            let selected = selected.map(|id| id.to_string());
            let tree = object_tree(ui)?;
            if (&tree.selected, &tree.selection) != (&selected, &selection) {
                if let Some(tree) = object_tree_mut(Rc::make_mut(ui)) {
                    (tree.selected, tree.selection) = (selected, selection);
                }
            }
        }
        cached.used = self.round;
        Some(cached.tree.clone())
    }

    /// When a panel was last rendered (0: never).
    fn age(&self, namespace: &str) -> u64 {
        self.trees
            .range((namespace.to_owned(), String::new(), None)..)
            .take_while(|(key, _)| key.0 == namespace)
            .map(|(_, cached)| cached.rendered)
            .min()
            .unwrap_or(0)
    }
}

impl WasmPanels {
    /// [`Self::refresh_within`] without a time limit.
    #[cfg(test)]
    pub fn refresh(&mut self, engine: &Engine) {
        self.refresh_within(engine, None);
    }

    /// The refresh of one frame. Panels are asked when the project, the
    /// selection or the tabs changed, right after an edit made in a panel,
    /// and else a few times a second: asking all of them takes longer than
    /// drawing a frame. Returns when to do it again, if something shown may
    /// be older than what there is.
    pub fn refresh_frame(
        &mut self,
        engine: &Engine,
        budget: std::time::Duration,
    ) -> Option<std::time::Duration> {
        let stamp = self.stamp(engine);
        if let Some((at, asked, stale)) = &self.asked {
            let age = at.elapsed();
            let wait = if *asked == stamp {
                stale.unwrap_or(ASK_INTERVAL)
            } else if asked.same_view(&stamp) {
                TREE_INTERVAL
            } else {
                std::time::Duration::ZERO
            };
            if self.urgent.is_empty() && age < wait {
                return Some(wait - age);
            }
        }
        let stale = self.refresh_within(engine, Some(budget));
        let again = stale.then_some(if self.cut_short {
            CATCH_UP
        } else {
            TREE_INTERVAL
        });
        self.asked = Some((std::time::Instant::now(), stamp, again));
        again
    }

    /// Take over what the loaded plugins offer: menus and panels.
    fn list_plugins(&mut self, host: &WasmHost, state: &mut ToolState) {
        let faulted = |plugins: &[PluginStatus]| -> BTreeMap<String, String> {
            plugins
                .iter()
                .filter(|plugin| plugin.state == State::Faulted)
                .map(|plugin| (plugin.id.clone(), plugin.reason.clone().unwrap_or_default()))
                .collect()
        };
        let known = faulted(&self.plugins);
        self.plugins = host.status();
        for (id, reason) in faulted(&self.plugins) {
            if !known.contains_key(&id) {
                self.status = Some(format!("Ошибка: плагин {id} остановлен: {reason}"));
            }
        }
        state.menus = self
            .plugins
            .iter()
            .filter(|plugin| plugin.state == State::Active)
            .flat_map(|plugin| {
                plugin
                    .menus
                    .iter()
                    .map(|entry| (plugin.namespace.clone(), entry.clone()))
            })
            .collect();
        let extension_panels: Vec<_> = host
            .panels()
            .into_iter()
            .filter(|(namespace, _)| tool(namespace).is_none())
            .collect();
        self.panel_contexts = extension_panels
            .iter()
            .filter_map(|(namespace, panel)| {
                let key = PanelKey {
                    namespace: namespace.clone(),
                    id: panel.id.clone(),
                };
                Some((key, panel.context.clone()?))
            })
            .collect();
        state.windows = extension_panels
            .iter()
            .filter(|(_, panel)| panel.window)
            .map(|(namespace, panel)| {
                panel_tab_id(&PanelKey {
                    namespace: namespace.clone(),
                    id: panel.id.clone(),
                })
            })
            .collect();
        self.available = extension_panels
            .into_iter()
            .map(|(namespace, panel)| {
                (
                    PanelKey {
                        namespace,
                        id: panel.id,
                    },
                    panel.title,
                )
            })
            .collect();
    }

    fn stamp(&self, engine: &Engine) -> SceneStamp {
        let session = engine.services().get::<ProjectSession>();
        SceneStamp {
            revision: session.map_or((0, 0), |session| {
                (session.document_generation(), session.revision())
            }),
            saved: session.is_some_and(|session| !session.is_dirty()),
            prefab: session.and_then(ProjectSession::prefab_state),
            path: session.and_then(|session| session.path().map(Into::into)),
            selection: session.map_or_else(Vec::new, |session| session.selection().to_vec()),
            file: session
                .and_then(ProjectSession::selected_file)
                .map(|file| file.relative_path.clone()),
            catalog: session.is_some_and(|session| session.catalog_target().is_some()),
            tabs: self.open_tabs.clone(),
        }
    }

    /// Read plugin status and render trees of open panels and active tool
    /// providers. Read commands cannot change engine state, so this is safe
    /// before every frame. About `budget` is spent on trees whose context
    /// changed (a scene edited every frame changes most of them);
    /// the others keep their last tree. Returns whether any did: refresh
    /// again soon.
    pub fn refresh_within(&mut self, engine: &Engine, budget: Option<std::time::Duration>) -> bool {
        let shared = tools();
        let mut state = shared.borrow_mut();
        state.active.clear();
        state.repeated.clear();
        state.providers.clear();
        let Some(host) = engine.services().get::<WasmHost>() else {
            self.plugins.clear();
            self.available.clear();
            state.windows.clear();
            self.panel_contexts.clear();
            self.trees.clear();
            return false;
        };
        if self.dir.is_none() {
            self.dir = Some(host.dir().to_path_buf());
        }
        if self.config.is_none() {
            match HostConfig::load(host.dir()) {
                Ok(config) => self.config = Some(config),
                Err(error) => self.config_error = error.0,
            }
        }
        let revision = host.revision();
        if budget.is_none() || self.listed != Some(revision) {
            self.listed = Some(revision);
            self.list_plugins(host, &mut state);
        }
        let session = engine.services().get::<ProjectSession>();
        crate::wasm_widgets::set_asset_root(session.map(|session| session.root().to_path_buf()));
        crate::object_select::list(session);
        if let Some(session) = session {
            session.set_brief_lists(true);
        }
        let selected = session.and_then(ProjectSession::selected);
        let selection: Vec<u32> =
            session.map_or_else(Vec::new, |session| session.selection().to_vec());
        // Further components are shown for one object at a time.
        let repeats: Vec<(u32, axiom_project::Repeatable)> = match (session, &selection[..]) {
            (Some(session), [id]) => {
                let project = session.project();
                project
                    .extras_of(*id)
                    .map(|node| (node, project.extras[&node].component))
                    .collect()
            }
            _ => Vec::new(),
        };
        let selected_file = session
            .filter(|_| selected.is_none())
            .and_then(ProjectSession::selected_file)
            .map(|file| file.relative_path.to_string_lossy().replace('\\', "/"));
        // The Hierarchy shows nothing but the scene: a large one takes
        // milliseconds to list.
        let stamp = self.stamp(engine);
        let same_scene = budget.is_some()
            && self
                .hierarchy
                .as_ref()
                .is_some_and(|shown| shown.same_scene(&stamp));
        self.round += 1;
        let urgent = std::mem::take(&mut self.urgent);
        let mut renderer = Renderer {
            engine,
            trees: &mut self.trees,
            urgent: &urgent,
            round: self.round,
            start: std::time::Instant::now(),
            budget,
            stale: false,
            cut_short: false,
            worked: false,
        };
        let providers: BTreeMap<&str, &PluginStatus> = self
            .plugins
            .iter()
            // A faulted one shows its error in its place.
            .filter(|plugin| plugin.state != State::Skipped)
            .filter_map(|plugin| Some((plugin.role.as_deref()?, plugin)))
            .collect();
        // The trees rendered longest ago get this frame's time first.
        let mut roles: Vec<(u64, &ToolRole)> = TOOL_ROLES
            .iter()
            .map(|tool| (renderer.age(tool.role), tool))
            .collect();
        roles.sort_by_key(|(age, _)| *age);
        for (_, tool) in roles {
            let Some(provider) = providers.get(tool.role) else {
                continue;
            };
            state.providers.insert(tool.role, provider.id.clone());
            let mut absent = false;
            let (subject, input) = match tool.kind {
                ToolKind::Tab => (None, json!({})),
                ToolKind::Section => match selected {
                    // Several objects: only components all of them have
                    // (edits in the section apply to every one).
                    Some(_)
                        if selection.len() > 1
                            && !session.is_some_and(|session| {
                                section_shared(session, tool.role, &selection)
                            }) =>
                    {
                        continue
                    }
                    Some(id) => {
                        // Most sections edit a component this object does
                        // not have: nothing to ask their plugins.
                        absent = section_by_component(tool.role)
                            && session
                                .is_some_and(|session| !section_shared(session, tool.role, &[id]));
                        (Some(id), json!({ "id": id }))
                    }
                    None => continue,
                },
                ToolKind::FileSection => match &selected_file {
                    Some(path) => (None, json!({ "path": path })),
                    None => continue,
                },
                ToolKind::Catalog
                    if session.is_some_and(|session| session.catalog_target().is_some()) =>
                {
                    (None, json!({}))
                }
                ToolKind::Catalog => continue,
            };
            let version = provider.state_version;
            // A provider may name another context for its panel.
            let command = provider
                .panels
                .iter()
                .find(|panel| panel.id == tool.panel)
                .and_then(|panel| panel.context.as_deref())
                .unwrap_or(tool.context);
            let tree = if absent {
                Ok(Rc::new(Ui::column([])))
            } else {
                let place = (tool.role, tool.panel, subject);
                let kept = (tool.role == HIERARCHY_TOOL && same_scene)
                    .then(|| renderer.kept(place, version, &selection, selected))
                    .flatten();
                kept.unwrap_or_else(|| {
                    let mut context = engine.observe(command, input).unwrap_or(Value::Null);
                    if tool.role != HIERARCHY_TOOL {
                        return renderer.tree(place, version, context);
                    }
                    compact_nodes(&mut context);
                    let before = std::mem::take(&mut renderer.stale);
                    let mut tree = renderer.tree(place, version, context);
                    if let (false, Some(session)) = (renderer.stale, session) {
                        tree = renderer.list_scene(place, session).unwrap_or(tree);
                    }
                    self.hierarchy = (!renderer.stale).then(|| stamp.clone());
                    renderer.stale |= before;
                    tree
                })
            };
            for node in repeats
                .iter()
                .filter(|(_, component)| repeated_in(*component, tool.role))
                .map(|(node, _)| *node)
                .filter(|_| tool.kind == ToolKind::Section)
            {
                let context = engine
                    .observe(tool.context, json!({ "id": node }))
                    .unwrap_or(Value::Null);
                let mut tree = renderer.tree((tool.role, tool.panel, Some(node)), version, context);
                if let Ok(tree) = &mut tree {
                    number_components(Rc::make_mut(tree), node);
                }
                state.repeated.push((
                    tool.role,
                    ActiveTool {
                        provider: provider.id.clone(),
                        subject: Some(node),
                        tree,
                    },
                ));
            }
            state.active.insert(
                tool.role,
                ActiveTool {
                    provider: provider.id.clone(),
                    subject,
                    tree,
                },
            );
        }
        state.panels = self
            .available
            .iter()
            .map(|(key, title)| (panel_tab_id(key), (key.clone(), title.clone())))
            .collect();
        state.panel_trees.clear();
        let open: Vec<(u16, PanelKey)> = state
            .panels
            .iter()
            .filter(|(id, _)| self.open_tabs.contains(id))
            .map(|(id, (key, _))| (*id, key.clone()))
            .collect();
        for (id, key) in open {
            let context = self
                .panel_contexts
                .iter()
                .find(|(known, _)| *known == key)
                .map(|(_, command)| engine.observe(command, json!({})).unwrap_or(Value::Null));
            let version = self
                .plugins
                .iter()
                .find(|plugin| plugin.namespace == key.namespace)
                .map_or(0, |plugin| plugin.state_version);
            let tree = match context {
                Some(context) => renderer.tree((&key.namespace, &key.id, None), version, context),
                None => axiom_wasm::panel(engine, &key.namespace, &key.id)
                    .map_err(|error| error.0)
                    .and_then(|value| {
                        serde_json::from_value::<Ui>(value)
                            .map(Rc::new)
                            .map_err(|error| format!("invalid UI tree: {error}"))
                    }),
            };
            state.panel_trees.insert(id, tree);
        }
        if let Some(session) = session {
            session.set_brief_lists(false);
        }
        let stale = renderer.stale;
        self.cut_short = renderer.cut_short;
        // Trees of objects and panels no longer shown.
        let round = self.round;
        self.trees.retain(|_, cached| cached.used == round);
        stale
    }

    /// Extension panel tabs present in the editor (docked or in a window).
    pub fn set_open_tabs(&mut self, tabs: impl IntoIterator<Item = u16>) {
        self.open_tabs = tabs.into_iter().collect();
    }

    /// Panel tabs the person opened (true) or closed (false) in Settings.
    pub fn take_tab_requests(&mut self) -> Vec<(u16, bool)> {
        std::mem::take(&mut self.tab_requests)
    }

    fn save_config(&mut self, edit: impl FnOnce(&mut HostConfig)) {
        let (Some(dir), Some(config)) = (&self.dir, &mut self.config) else {
            return;
        };
        let mut candidate = config.clone();
        edit(&mut candidate);
        if let Err(error) = std::fs::create_dir_all(dir)
            .map_err(|error| axiom_core::Error(error.to_string()))
            .and_then(|()| candidate.save(dir))
        {
            self.config_error =
                format!("Не удалось сохранить {}: {error}", axiom_wasm::CONFIG_FILE);
            return;
        }
        *config = candidate;
        self.config_changed = true;
        self.config_error.clear();
    }

    /// The WASM part of Settings → Plugins.
    pub fn settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        ui.heading(t("WASM-плагины"));
        match &self.dir {
            Some(dir) => ui.small(t(&format!("Папка: {}", dir.display()))),
            None => ui.small(t("Папка plugins не подключена")),
        };
        ui.horizontal(|ui| {
            if ui.button(t("Перезагрузить изменённые")).clicked() {
                self.reload_requested = true;
            }
            ui.small(t("Без перезапуска редактора"));
        });
        if self.config_changed {
            ui.label(t(
                "Перезапустите AXIOM, чтобы включить, отключить или разрешить плагины.",
            ));
        }
        if !self.config_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, t(&self.config_error));
        }
        ui.add_space(8.0);
        ui.strong(t("Инструменты редактора"));
        {
            let shared = tools();
            let state = shared.borrow();
            for tool in &TOOL_ROLES {
                match state.providers.get(tool.role) {
                    Some(provider) => ui.small(format!("{}: {provider}", t(tool.title))),
                    None => ui.colored_label(
                        ui.visuals().warn_fg_color,
                        egui::RichText::new(t(&format!(
                            "{}: нет плагина роли {}",
                            tool.title, tool.role
                        )))
                        .small(),
                    ),
                };
            }
        }
        ui.add_space(8.0);
        ui.separator();
        if self.plugins.is_empty() {
            ui.small(t(
                "Плагины не найдены. Соберите: axiom plugin build <папка-плагина> plugins",
            ));
        }
        let mut toggle = None;
        let mut approve = None;
        let mut open_change = None;
        for plugin in &self.plugins {
            ui.push_id(("wasm_plugin", &plugin.id), |ui| {
                ui.horizontal_top(|ui| {
                    let details_width = (ui.available_width() - 112.0).max(0.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(details_width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(details_width);
                            ui.strong(&plugin.id);
                            let kind = match plugin.role.as_deref().and_then(tool) {
                                Some(tool) => t(&format!("инструмент «{}»", tool.title)),
                                None => match &plugin.role {
                                    Some(role) => t(&format!("роль {role}")),
                                    None => t("расширение"),
                                },
                            };
                            ui.small(format!("WASM · v{} · {kind}", plugin.version));
                            let state = match plugin.state {
                                State::Active => "Активен".to_string(),
                                State::Faulted => {
                                    format!("Сбой: {}", plugin.reason.as_deref().unwrap_or(""))
                                }
                                State::Skipped => format!(
                                    "Не загружен: {}",
                                    plugin.reason.as_deref().unwrap_or("")
                                ),
                            };
                            ui.small(t(&state));
                            if !plugin.capabilities.is_empty() {
                                ui.small(t(&format!("Права: {}", plugin.capabilities.join(", "))));
                            }
                            let missing: Vec<_> =
                                self.config.as_ref().map_or(Vec::new(), |config| {
                                    plugin
                                        .capabilities
                                        .iter()
                                        .filter(|capability| {
                                            config
                                                .approved
                                                .get(&plugin.id)
                                                .is_none_or(|list| !list.contains(capability))
                                        })
                                        .cloned()
                                        .collect()
                                });
                            if !missing.is_empty()
                                && ui
                                    .button(t(&format!("Разрешить: {}", missing.join(", "))))
                                    .clicked()
                            {
                                approve = Some((plugin.id.clone(), plugin.capabilities.clone()));
                            }
                            for (key, title) in self
                                .available
                                .iter()
                                .filter(|(key, _)| key.namespace == plugin.namespace)
                            {
                                let id = panel_tab_id(key);
                                let mut open = self.open_tabs.contains(&id);
                                if ui
                                    .checkbox(&mut open, t(&format!("Панель «{title}»")))
                                    .changed()
                                {
                                    open_change = Some((id, open));
                                }
                            }
                        },
                    );
                    let disabled = self
                        .config
                        .as_ref()
                        .is_some_and(|config| config.disabled.contains(&plugin.id));
                    let mut enabled = !disabled;
                    if crate::system_ui::toggle(ui, &mut enabled).changed() {
                        toggle = Some((plugin.id.clone(), enabled));
                    }
                    ui.small(if enabled { t("Вкл") } else { t("Выкл") });
                });
                ui.add_space(4.0);
                ui.separator();
            });
        }
        if let Some((id, enabled)) = toggle {
            self.save_config(|config| {
                config.disabled.retain(|disabled| disabled != &id);
                if !enabled {
                    config.disabled.push(id);
                }
            });
        }
        if let Some((id, capabilities)) = approve {
            self.save_config(|config| {
                config.approved.insert(id, capabilities);
            });
        }
        if let Some(change) = open_change {
            self.tab_requests.push(change);
        }
    }

    /// Send queued actions to the plugins. Returns true if anything ran.
    pub fn apply(&mut self, engine: &mut Engine) -> bool {
        let mut ran = false;
        if std::mem::take(&mut self.reload_requested) {
            ran = true;
            self.asked = None;
            self.status = Some(match engine.invoke("wasm.reload_changed", json!({})) {
                Ok(result) => {
                    let count = |key: &str| result[key].as_array().map_or(0, Vec::len);
                    let mut text = format!(
                        "Плагины: перезагружено {}, без изменений {}, ошибок {}",
                        count("reloaded"),
                        result["unchanged"],
                        count("failed")
                    );
                    if let Some(failure) = result["failed"].get(0) {
                        text.push_str(&format!(
                            " — {}: {}",
                            failure["id"].as_str().unwrap_or("?"),
                            failure["error"].as_str().unwrap_or("?")
                        ));
                    }
                    text
                }
                Err(error) => format!("Ошибка перезагрузки плагинов: {error}"),
            });
        }
        let menu_actions = std::mem::take(&mut tools().borrow_mut().menu_actions);
        for (namespace, action, pasted) in menu_actions {
            ran = true;
            self.asked = None;
            let mut input = json!({ "action": action });
            if let Some(text) = pasted {
                input["clipboard"] = Value::String(text);
            }
            match engine.invoke(&format!("{namespace}.menu"), input) {
                // An action may put text on the system clipboard.
                Ok(output) => {
                    if let Some(text) = output.get("clipboard").and_then(Value::as_str) {
                        if text.len() <= CLIPBOARD_LIMIT {
                            tools().borrow_mut().clipboard_out = Some(text.to_owned());
                        }
                    }
                }
                Err(error) => self.status = Some(format!("{namespace}: {error}")),
            }
        }
        let events = std::mem::take(&mut tools().borrow_mut().events);
        // Edits sent while the pointer is held (dragging a slider or a
        // number) undo as one step, like a gizmo drag.
        let held = POINTER_HELD.with(|held| held.replace(false));
        if held && !events.is_empty() && !self.grouping {
            if let Some(session) = engine.services_mut().get_mut::<ProjectSession>() {
                session.begin_edit_group();
                self.grouping = true;
            }
        }
        for (key, action, value) in events {
            ran = true;
            if key.namespace != PROJECT_COMMANDS {
                self.urgent.insert(key.namespace.clone());
            }
            // Everything one event changes (an edit applied to several
            // selected objects) undoes as one step.
            let single = !self.grouping;
            if single {
                if let Some(session) = engine.services_mut().get_mut::<ProjectSession>() {
                    session.begin_edit_group();
                }
            }
            // Trees of objects change the selection themselves.
            let done = if [PROJECT_COMMANDS, PLUGIN_COMMANDS].contains(&&*key.namespace) {
                self.asked = None;
                engine
                    .invoke(&format!("{}.{action}", key.namespace), value)
                    .map(|_| ())
            } else {
                // It looks at what it edits first.
                brief(engine, true);
                let done = axiom_wasm::panel_event(engine, &key.namespace, &key.id, &action, value);
                brief(engine, false);
                done.map(|_| ())
            };
            if let Err(error) = done {
                self.status = Some(format!("{}: {error}", key.namespace));
            }
            if single {
                if let Some(session) = engine.services_mut().get_mut::<ProjectSession>() {
                    session.end_edit_group();
                }
            }
        }
        if !held && self.grouping {
            self.grouping = false;
            if let Some(session) = engine.services_mut().get_mut::<ProjectSession>() {
                session.end_edit_group();
            }
        }
        ran
    }
}

/// See [`ProjectSession::brief_lists`].
fn brief(engine: &Engine, on: bool) {
    if let Some(session) = engine.services().get::<ProjectSession>() {
        session.set_brief_lists(on);
    }
}

/// Plugin data blocks for saving with the project.
pub(crate) fn export_data(engine: &Engine) -> Option<BTreeMap<String, Value>> {
    engine
        .observe("wasm.data_export", json!({}))
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
}

/// Hand a project's plugin data to the engine and restart plugins so they
/// re-read it in their start hooks.
pub(crate) fn import_data(engine: &mut Engine, data: &BTreeMap<String, Value>) -> Option<String> {
    let host = engine.services().get::<WasmHost>()?.clone();
    if let Err(error) = engine.invoke("wasm.data_import", json!(data)) {
        return Some(format!("Данные плагинов не загружены: {error}"));
    }
    let mut failures = Vec::new();
    for id in host.ids() {
        if let Err(error) = engine.invoke("wasm.restart", json!({"id": id})) {
            failures.push(format!("{id}: {error}"));
        }
    }
    (!failures.is_empty()).then(|| format!("Перезапуск плагинов: {}", failures.join("; ")))
}

pub(crate) fn push(events: &mut Vec<Event>, key: &PanelKey, action: &str, value: Value) {
    events.push((key.clone(), action.to_owned(), value));
}

fn render(ui: &mut egui::Ui, tree: &Ui, key: &PanelKey, events: &mut Vec<Event>, depth: usize) {
    if depth == 0 && ui.input(|input| input.pointer.any_down()) {
        POINTER_HELD.with(|held| held.set(true));
    }
    if depth > MAX_DEPTH {
        ui.colored_label(ui.visuals().error_fg_color, "UI tree is too deep");
        return;
    }
    match tree {
        Ui::Column { children } => {
            ui.vertical(|ui| {
                for child in children.iter().take(MAX_CHILDREN) {
                    render(ui, child, key, events, depth + 1);
                }
            });
        }
        Ui::Row { children } => {
            ui.horizontal_wrapped(|ui| {
                for child in children.iter().take(MAX_CHILDREN) {
                    render(ui, child, key, events, depth + 1);
                }
            });
        }
        Ui::Heading { text } => {
            ui.heading(t(text));
        }
        Ui::Label { text } => {
            ui.label(t(text));
        }
        Ui::Separator => {
            ui.separator();
        }
        Ui::Button {
            text,
            action,
            selected,
            disabled,
            tooltip,
        } => {
            let response =
                ui.add_enabled(!*disabled, egui::Button::new(t(text)).selected(*selected));
            let response = if tooltip.is_empty() {
                response
            } else {
                response.on_hover_text(t(tooltip))
            };
            if response.clicked() {
                push(events, key, action, Value::Null);
            }
        }
        Ui::Hint { text } => {
            ui.label(egui::RichText::new(t(text)).small().weak());
        }
        Ui::Checkbox {
            text,
            value,
            action,
        } => {
            let mut checked = *value;
            if ui.checkbox(&mut checked, t(text)).changed() {
                push(events, key, action, json!(checked));
            }
        }
        Ui::Slider {
            text,
            value,
            min,
            max,
            action,
        } => {
            if !(min.is_finite() && max.is_finite() && min <= max && value.is_finite()) {
                ui.colored_label(ui.visuals().error_fg_color, "invalid slider range");
                return;
            }
            let mut current = *value;
            if ui
                .add(egui::Slider::new(&mut current, *min..=*max).text(t(text)))
                .changed()
            {
                push(events, key, action, json!(current));
            }
        }
        Ui::TextInput {
            text,
            value,
            action,
            hint,
            live,
        } => {
            let id = ui.id().with(("wasm_text", action));
            let mut buffer = ui
                .data(|data| data.get_temp::<String>(id))
                .unwrap_or_else(|| value.clone());
            let response = ui
                .horizontal(|ui| {
                    if !text.is_empty() {
                        ui.label(t(text));
                    }
                    let mut edit = egui::TextEdit::singleline(&mut buffer).hint_text(t(hint));
                    if *live {
                        edit = edit.desired_width(ui.available_width().clamp(80.0, 220.0));
                    }
                    ui.add(edit)
                })
                .inner;
            if *live && response.changed() {
                push(events, key, action, json!(buffer));
            }
            if response.has_focus() {
                ui.data_mut(|data| data.insert_temp(id, buffer));
            } else {
                if !*live && response.lost_focus() && &buffer != value {
                    push(events, key, action, json!(buffer));
                }
                ui.data_mut(|data| data.remove::<String>(id));
            }
        }
        Ui::TextArea {
            text,
            value,
            rows,
            code,
            read_only: true,
            ..
        } => {
            if !text.is_empty() {
                ui.label(t(text));
            }
            let mut shown = value.as_str();
            let mut viewer = egui::TextEdit::multiline(&mut shown)
                .desired_rows((*rows).clamp(1, 60) as usize)
                .desired_width(f32::INFINITY);
            if *code {
                viewer = viewer.code_editor();
            }
            ui.add(viewer);
        }
        Ui::TextArea {
            text,
            value,
            rows,
            code,
            action,
            ..
        } => {
            let id = ui.id().with(("wasm_text_area", action));
            let mut buffer = ui
                .data(|data| data.get_temp::<String>(id))
                .unwrap_or_else(|| value.clone());
            ui.label(t(text));
            let mut editor = egui::TextEdit::multiline(&mut buffer)
                .desired_rows((*rows).clamp(1, 60) as usize)
                .desired_width(f32::INFINITY);
            if *code {
                editor = editor.code_editor();
            }
            let response = ui.add(editor);
            if response.has_focus() {
                ui.data_mut(|data| data.insert_temp(id, buffer));
            } else {
                if response.lost_focus() && &buffer != value {
                    push(events, key, action, json!(buffer));
                }
                ui.data_mut(|data| data.remove::<String>(id));
            }
        }
        Ui::Color {
            text,
            value,
            action,
        } => {
            let mut color = value.map(|channel| {
                if channel.is_finite() {
                    channel.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            });
            ui.horizontal(|ui| {
                ui.label(t(text));
                if ui.color_edit_button_rgba_unmultiplied(&mut color).changed() {
                    push(events, key, action, json!(color));
                }
            });
        }
        Ui::Number {
            text,
            value,
            speed,
            action,
            mixed,
        } => {
            if !value.is_finite() || !speed.is_finite() {
                ui.colored_label(ui.visuals().error_fg_color, "invalid number");
                return;
            }
            let mut current = *value;
            ui.horizontal(|ui| {
                ui.label(t(text));
                if ui
                    .add(crate::wasm_widgets::mixed_drag(
                        egui::DragValue::new(&mut current).speed(*speed),
                        *mixed,
                    ))
                    .changed()
                {
                    push(events, key, action, json!(current));
                }
            });
        }
        Ui::Select {
            text,
            value,
            options,
            action,
            objects,
            tooltip,
        } => {
            let shown = ui.horizontal(|ui| {
                ui.label(t(text));
                let chosen = select(ui, action, value, options, objects.as_ref(), None);
                if let Some(chosen) = chosen {
                    push(events, key, action, json!(chosen));
                }
            });
            if !tooltip.is_empty() {
                shown.response.on_hover_text(t(tooltip));
            }
        }
        Ui::Graph(graph) => graph_widget(ui, graph, key, events),
        Ui::Tree(tree) => crate::wasm_widgets::tree(ui, tree, key, events),
        Ui::Split {
            id,
            left,
            right,
            width,
        } => {
            let (mut left_events, mut right_events) = (Vec::new(), Vec::new());
            crate::wasm_widgets::split(
                ui,
                id,
                *width,
                |ui| render(ui, left, key, &mut left_events, depth + 1),
                |ui| render(ui, right, key, &mut right_events, depth + 1),
            );
            events.extend(left_events);
            events.extend(right_events);
        }
        Ui::Assets(assets) => crate::wasm_widgets::assets(ui, assets, key, events),
        Ui::Breadcrumbs { items, action } => {
            crate::wasm_widgets::breadcrumbs(ui, items, action, key, events)
        }
        Ui::Menu {
            text,
            items,
            search,
            wide,
            groups,
        } if !groups.is_empty() => {
            crate::wasm_widgets::component_menu(ui, text, items, groups, key, events)
        }
        Ui::Menu {
            text,
            items,
            search,
            wide,
            ..
        } => crate::wasm_widgets::menu(ui, text, items, *search, *wide, key, events),
        Ui::Image { path, size } => crate::wasm_widgets::image(ui, path, *size),
        Ui::Timeline(timeline) => crate::wasm_widgets::timeline(ui, timeline, key, events),
        Ui::Plot {
            values,
            min,
            max,
            marker,
            height,
        } => crate::wasm_widgets::plot(ui, values, *min, *max, *marker, *height),
        Ui::Component {
            id,
            title,
            icon,
            open,
            menu,
            children,
            enabled,
        } => crate::wasm_widgets::component(
            ui,
            key,
            id,
            title,
            icon,
            *open,
            menu,
            enabled.as_ref(),
            events,
            |ui, events| {
                for child in children.iter().take(MAX_CHILDREN) {
                    render(ui, child, key, events, depth + 1);
                }
            },
        ),
        Ui::Property { text, children } => {
            // The fields of a script are named by its author.
            let own = key.namespace == SCRIPT_TOOL && text.is_ascii();
            let text = if own { text.clone() } else { t(text) };
            crate::wasm_widgets::property(ui, text, children, |ui, child| {
                field(ui, child, key, events, depth + 1)
            })
        }
        Ui::Vector {
            values,
            speed,
            action,
            mixed,
            labels,
        } => crate::wasm_widgets::vector(ui, values, mixed, labels, *speed, action, key, events),
        Ui::Slot { name } => slot(ui, name, depth),
        Ui::Icon { kind } => crate::wasm_widgets::icon(ui, kind),
    }
}

/// A value widget inside `Ui::Property`: no own label, full width.
fn field(ui: &mut egui::Ui, tree: &Ui, key: &PanelKey, events: &mut Vec<Event>, depth: usize) {
    let width = ui.available_width();
    match tree {
        Ui::Number {
            value,
            speed,
            action,
            mixed,
            ..
        } if value.is_finite() && speed.is_finite() => {
            let mut current = *value;
            if ui
                .add_sized(
                    [width, 18.0],
                    crate::wasm_widgets::mixed_drag(
                        egui::DragValue::new(&mut current)
                            .speed(*speed)
                            .max_decimals(3),
                        *mixed,
                    ),
                )
                .changed()
            {
                push(events, key, action, json!(current));
            }
        }
        Ui::Select {
            value,
            options,
            action,
            objects,
            tooltip,
            ..
        } => {
            let shown =
                ui.scope(|ui| select(ui, action, value, options, objects.as_ref(), Some(width)));
            if let Some(chosen) = shown.inner {
                push(events, key, action, json!(chosen));
            }
            if !tooltip.is_empty() {
                shown.response.on_hover_text(t(tooltip));
            }
        }
        Ui::Slider {
            value,
            min,
            max,
            action,
            ..
        } if min.is_finite() && max.is_finite() && min <= max && value.is_finite() => {
            let mut current = *value;
            ui.spacing_mut().slider_width = (width - 58.0).max(40.0);
            if ui
                .add(egui::Slider::new(&mut current, *min..=*max))
                .changed()
            {
                push(events, key, action, json!(current));
            }
        }
        Ui::Checkbox {
            value,
            action,
            text,
        } => {
            let mut checked = *value;
            // Inside a property the label column names the row, so the
            // checkbox's own text becomes its tooltip.
            let response = ui.checkbox(&mut checked, "");
            let response = if text.is_empty() {
                response
            } else {
                response.on_hover_text(t(text))
            };
            if response.changed() {
                push(events, key, action, json!(checked));
            }
        }
        Ui::Color { value, action, .. } => {
            let mut color = value.map(|channel| {
                if channel.is_finite() {
                    channel.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            });
            if ui.color_edit_button_rgba_unmultiplied(&mut color).changed() {
                push(events, key, action, json!(color));
            }
        }
        Ui::TextInput {
            value,
            action,
            hint,
            live,
            ..
        } => {
            let id = ui.id().with(("wasm_text", action));
            let mut buffer = ui
                .data(|data| data.get_temp::<String>(id))
                .unwrap_or_else(|| value.clone());
            let response = ui.add(
                egui::TextEdit::singleline(&mut buffer)
                    .hint_text(t(hint))
                    .desired_width(width),
            );
            if *live && response.changed() {
                push(events, key, action, json!(buffer));
            }
            if response.has_focus() {
                ui.data_mut(|data| data.insert_temp(id, buffer));
            } else {
                if !*live && response.lost_focus() && &buffer != value {
                    push(events, key, action, json!(buffer));
                }
                ui.data_mut(|data| data.remove::<String>(id));
            }
        }
        other => render(ui, other, key, events, depth),
    }
}

/// Host content placed by `Ui::Slot`.
fn slot(ui: &mut egui::Ui, name: &str, depth: usize) {
    if name == COMPONENTS_SLOT && depth < MAX_DEPTH {
        draw_sections(ui);
    }
}

/// Slot name for the Inspector's component sections.
const COMPONENTS_SLOT: &str = "inspector.components";

fn has_slot(tree: &Ui, name: &str) -> bool {
    match tree {
        Ui::Slot { name: slot } => slot == name,
        Ui::Column { children }
        | Ui::Row { children }
        | Ui::Property { children, .. }
        | Ui::Component { children, .. } => children.iter().any(|child| has_slot(child, name)),
        Ui::Split { left, right, .. } => has_slot(left, name) || has_slot(right, name),
        _ => false,
    }
}

/// Per-graph interaction state kept in egui memory.
#[derive(Clone, Default)]
struct GraphView {
    pan: egui::Vec2,
    drag: Option<(String, egui::Vec2)>,
    wire: Option<(String, String)>,
}

fn pin_y(rect: egui::Rect, index: usize) -> f32 {
    rect.top() + HEADER + PIN_ROW * (index as f32 + 0.5)
}

fn bezier(painter: &egui::Painter, from: egui::Pos2, to: egui::Pos2, stroke: egui::Stroke) {
    let dx = ((to.x - from.x).abs() * 0.5).max(40.0);
    let points = [
        from,
        from + egui::vec2(dx, 0.0),
        to - egui::vec2(dx, 0.0),
        to,
    ];
    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
        points,
        false,
        egui::Color32::TRANSPARENT,
        stroke,
    ));
}

fn midpoint(from: egui::Pos2, to: egui::Pos2) -> egui::Pos2 {
    let dx = ((to.x - from.x).abs() * 0.5).max(40.0);
    let c1 = from + egui::vec2(dx, 0.0);
    let c2 = to - egui::vec2(dx, 0.0);
    egui::pos2(
        0.125 * from.x + 0.375 * c1.x + 0.375 * c2.x + 0.125 * to.x,
        0.125 * from.y + 0.375 * c1.y + 0.375 * c2.y + 0.125 * to.y,
    )
}

fn graph_widget(ui: &mut egui::Ui, graph: &Graph, key: &PanelKey, events: &mut Vec<Event>) {
    let id = ui.id().with(("wasm_graph", &graph.id));
    let mut view: GraphView = ui.data(|data| data.get_temp(id)).unwrap_or_default();
    let send = |events: &mut Vec<Event>, action: GraphAction| {
        let (name, value) = action.to_event(&graph.id);
        push(events, key, &name, value);
    };
    let height = graph.height.clamp(120.0, 2000.0);
    let size = egui::vec2(ui.available_width().max(240.0), height);
    let (response, painter) = ui.allocate_painter(size, egui::Sense::click_and_drag());
    let rect = response.rect;
    let painter = painter.with_clip_rect(rect);
    let visuals = ui.visuals().clone();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    if response.dragged_by(egui::PointerButton::Middle)
        || response.dragged_by(egui::PointerButton::Secondary)
    {
        view.pan += response.drag_delta();
    }
    let origin = rect.min + view.pan;
    let spacing = 24.0;
    let grid = visuals.weak_text_color().gamma_multiply(0.25);
    let start = egui::pos2(
        rect.left() + view.pan.x.rem_euclid(spacing),
        rect.top() + view.pan.y.rem_euclid(spacing),
    );
    let mut y = start.y;
    while y < rect.bottom() {
        let mut x = start.x;
        while x < rect.right() {
            painter.circle_filled(egui::pos2(x, y), 1.0, grid);
            x += spacing;
        }
        y += spacing;
    }

    let rects: BTreeMap<&str, egui::Rect> = graph
        .nodes
        .iter()
        .take(MAX_CHILDREN)
        .map(|node| {
            let mut min = origin + egui::vec2(node.x, node.y);
            if let Some((dragged, offset)) = &view.drag {
                if dragged == &node.id {
                    min += *offset;
                }
            }
            let rows = node.inputs.len().max(node.outputs.len()).max(1) as f32;
            let size = egui::vec2(NODE_WIDTH, HEADER + rows * PIN_ROW + 6.0);
            (node.id.as_str(), egui::Rect::from_min_size(min, size))
        })
        .collect();
    let output_pos = |node: &str, pin: &str| -> Option<egui::Pos2> {
        let found = graph.nodes.iter().find(|candidate| candidate.id == node)?;
        let index = found.outputs.iter().position(|name| name == pin)?;
        let rect = rects.get(node)?;
        Some(egui::pos2(rect.right(), pin_y(*rect, index)))
    };
    let input_pos = |node: &str, pin: &str| -> Option<egui::Pos2> {
        let found = graph.nodes.iter().find(|candidate| candidate.id == node)?;
        let index = found.inputs.iter().position(|name| name == pin)?;
        let rect = rects.get(node)?;
        Some(egui::pos2(rect.left(), pin_y(*rect, index)))
    };

    let edge_color = visuals.widgets.active.fg_stroke.color;
    for (index, edge) in graph.edges.iter().take(MAX_CHILDREN * 4).enumerate() {
        let (Some(from), Some(to)) = (
            output_pos(&edge.from, &edge.from_pin),
            input_pos(&edge.to, &edge.to_pin),
        ) else {
            continue;
        };
        bezier(&painter, from, to, egui::Stroke::new(2.0_f32, edge_color));
        let handle = midpoint(from, to);
        let handle_response = ui
            .interact(
                egui::Rect::from_center_size(handle, egui::vec2(12.0, 12.0)),
                id.with(("edge", index)),
                egui::Sense::click(),
            )
            .on_hover_text(t("Нажмите, чтобы удалить связь"));
        let color = if handle_response.hovered() {
            visuals.error_fg_color
        } else {
            edge_color
        };
        painter.circle_filled(handle, 4.0, color);
        if handle_response.clicked() {
            send(events, GraphAction::Disconnect(edge.clone()));
        }
    }

    let text_color = visuals.strong_text_color();
    for node in graph.nodes.iter().take(MAX_CHILDREN) {
        let Some(&node_rect) = rects.get(node.id.as_str()) else {
            continue;
        };
        let node_response = ui.interact(
            node_rect,
            id.with(("node", &node.id)),
            egui::Sense::click_and_drag(),
        );
        if node_response.drag_started_by(egui::PointerButton::Primary) {
            view.drag = Some((node.id.clone(), egui::Vec2::ZERO));
        }
        if node_response.dragged_by(egui::PointerButton::Primary) {
            if let Some((dragged, offset)) = &mut view.drag {
                if dragged == &node.id {
                    *offset += node_response.drag_delta();
                }
            }
        }
        if node_response.drag_stopped() {
            if let Some((dragged, offset)) = view.drag.take() {
                if dragged == node.id && offset.length() > 0.5 {
                    send(
                        events,
                        GraphAction::Move {
                            id: node.id.clone(),
                            x: node.x + offset.x,
                            y: node.y + offset.y,
                        },
                    );
                }
            }
        }
        if node_response.clicked() {
            send(events, GraphAction::Select(Some(node.id.clone())));
        }
        node_response.context_menu(|ui| {
            if ui.button(t("Удалить узел")).clicked() {
                send(events, GraphAction::Delete(node.id.clone()));
                ui.close_menu();
            }
        });

        let selected = graph.selected.as_deref() == Some(node.id.as_str());
        let header_color = node
            .color
            .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
            .unwrap_or(visuals.widgets.inactive.bg_fill);
        painter.rect_filled(node_rect, 6.0, visuals.window_fill);
        painter.rect_filled(
            egui::Rect::from_min_size(node_rect.min, egui::vec2(NODE_WIDTH, HEADER)),
            6.0,
            header_color,
        );
        let outline = if selected {
            egui::Stroke::new(2.0_f32, visuals.selection.stroke.color)
        } else {
            egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color)
        };
        painter.rect_stroke(node_rect, 6.0, outline, egui::StrokeKind::Inside);
        painter.text(
            node_rect.min + egui::vec2(8.0, HEADER * 0.5),
            egui::Align2::LEFT_CENTER,
            &node.title,
            egui::FontId::proportional(13.0),
            egui::Color32::WHITE,
        );
        if !node.subtitle.is_empty() {
            painter.text(
                egui::pos2(node_rect.right() - 8.0, node_rect.top() + HEADER * 0.5),
                egui::Align2::RIGHT_CENTER,
                &node.subtitle,
                egui::FontId::proportional(11.0),
                egui::Color32::from_white_alpha(200),
            );
        }
        for (index, pin) in node.inputs.iter().enumerate() {
            let pos = egui::pos2(node_rect.left(), pin_y(node_rect, index));
            painter.circle_filled(pos, PIN_RADIUS, edge_color);
            painter.text(
                pos + egui::vec2(10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                pin,
                egui::FontId::proportional(12.0),
                text_color,
            );
        }
        for (index, pin) in node.outputs.iter().enumerate() {
            let pos = egui::pos2(node_rect.right(), pin_y(node_rect, index));
            painter.circle_filled(pos, PIN_RADIUS, edge_color);
            painter.text(
                pos - egui::vec2(10.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                pin,
                egui::FontId::proportional(12.0),
                text_color,
            );
            let pin_response = ui
                .interact(
                    egui::Rect::from_center_size(pos, egui::vec2(16.0, 16.0)),
                    id.with(("out", &node.id, pin)),
                    egui::Sense::drag(),
                )
                .on_hover_text(t("Перетащите на вход другого узла"));
            if pin_response.drag_started() {
                view.wire = Some((node.id.clone(), pin.clone()));
            }
        }
    }

    if let Some((from, pin)) = view.wire.clone() {
        let pointer = ui.input(|input| input.pointer.latest_pos());
        if let (Some(start), Some(pointer)) = (output_pos(&from, &pin), pointer) {
            bezier(
                &painter,
                start,
                pointer,
                egui::Stroke::new(2.0_f32, visuals.selection.stroke.color),
            );
        }
        if ui.input(|input| input.pointer.any_released()) {
            view.wire = None;
            if let Some(pointer) = pointer {
                let target = graph.nodes.iter().find_map(|node| {
                    node.inputs.iter().find_map(|input| {
                        let pos = input_pos(&node.id, input)?;
                        (pos.distance(pointer) < 12.0 && node.id != from).then(|| Edge {
                            from: from.clone(),
                            from_pin: pin.clone(),
                            to: node.id.clone(),
                            to_pin: input.clone(),
                        })
                    })
                });
                if let Some(edge) = target {
                    send(events, GraphAction::Connect(edge));
                }
            }
        }
    }

    if response.clicked() {
        send(events, GraphAction::Select(None));
    }
    let hovered = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| rect.contains(pos));
    if hovered && !ui.ctx().wants_keyboard_input() {
        if let Some(selected) = &graph.selected {
            if ui.input(|input| input.key_pressed(egui::Key::Delete)) {
                send(events, GraphAction::Delete(selected.clone()));
            }
        }
    }
    ui.add_space(4.0);
    ui.weak(t(
        "ЛКМ — перетащить узел, от выхода к входу — связь, ПКМ/СКМ — сдвиг холста, Del — удалить",
    ));
    ui.data_mut(|data| data.insert_temp(id, view));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;
    use axiom_plugin_sdk::ui::{AssetsAction, GraphNode, Tree, TreeAction};

    fn key() -> PanelKey {
        PanelKey {
            namespace: "demo".into(),
            id: "main".into(),
        }
    }

    fn run(tree: &Ui, input: egui::RawInput) -> Vec<Event> {
        let ctx = egui::Context::default();
        let mut events = Vec::new();
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| render(ui, tree, &key(), &mut events, 0));
        });
        events
    }

    #[test]
    fn renders_every_widget_without_events() {
        let tree = Ui::column([
            Ui::heading("Title"),
            Ui::row([Ui::label("a"), Ui::separator(), Ui::button("Go", "go")]),
            Ui::checkbox("Loop", true, "loop"),
            Ui::slider("Speed", 1.0, 0.0, 2.0, "speed"),
            Ui::slider("Broken", 1.0, 2.0, 0.0, "broken"),
            Ui::text_input("Name", "x", "rename"),
            Ui::text_area("Source", "fn start(ctx) { ctx }", 4, true, "source"),
            Ui::color("Tint", [1.0, 0.5, 0.0, 1.0], "tint"),
            Ui::number("Scale", 1.0, 0.1, "scale"),
            Ui::select("Mode", "a", ["a".to_string(), "b".to_string()], "mode"),
            Ui::tree(Tree {
                id: "nodes".into(),
                rows: vec![
                    axiom_plugin_sdk::ui::TreeRow::new("1", "Root", 0).expandable(true),
                    axiom_plugin_sdk::ui::TreeRow::new("2", "Child", 1),
                ],
                selected: Some("2".into()),
                root: Some("Scene".into()),
                menu: vec![axiom_plugin_sdk::ui::MenuItem::new("Add", "add", false)],
                ..Tree::default()
            }),
            Ui::hint("hint"),
            Ui::button("On", "on").selected(true).disabled(true),
            Ui::text_input("", "", "search").with_hint("Search").live(),
            Ui::text_area("", "read only", 2, true, "view").read_only(),
            Ui::breadcrumbs(
                [
                    axiom_plugin_sdk::ui::Crumb::new("", "Assets"),
                    axiom_plugin_sdk::ui::Crumb::new("A", "A"),
                ],
                "go",
            ),
            Ui::menu(
                "Create",
                [axiom_plugin_sdk::ui::MenuItem::new("Folder", "new", false)],
            ),
            Ui::image("missing.png", 64.0),
            Ui::component(
                "c",
                "Transform",
                "transform",
                [axiom_plugin_sdk::ui::MenuItem::new("Reset", "reset", false)],
                [
                    Ui::property("Position", [Ui::vector([1.0, 2.0, 3.0], 0.1, "pos")]),
                    Ui::property(
                        "",
                        [
                            Ui::icon("object"),
                            Ui::text_input("", "Cube", "name"),
                            Ui::menu("⋮", []),
                        ],
                    ),
                    Ui::property("Mode", [Ui::select("", "a", ["a".to_string()], "mode")]),
                    Ui::property("On", [Ui::checkbox("", true, "on")]),
                    Ui::property("Tint", [Ui::color("", [1.0; 4], "tint")]),
                    Ui::property("Speed", [Ui::slider("", 1.0, 0.0, 2.0, "speed")]),
                    Ui::property("Scale", [Ui::number("", 1.0, 0.1, "scale")]),
                ],
            ),
            Ui::component("closed", "Closed", "", [], [Ui::label("hidden")]).collapsed(),
            Ui::slot("unknown"),
            Ui::vector([f64::NAN], 1.0, "bad"),
            Ui::search_menu(
                "Add",
                [axiom_plugin_sdk::ui::MenuItem::new("Box", "box", false)],
            ),
            Ui::split(
                "split",
                120.0,
                Ui::label("left"),
                Ui::assets(axiom_plugin_sdk::ui::Assets {
                    id: "files".into(),
                    items: vec![
                        axiom_plugin_sdk::ui::AssetItem::new("A", "A", "folder").folder(),
                        axiom_plugin_sdk::ui::AssetItem::new("a.rhai", "a", "script")
                            .detail("Script"),
                        axiom_plugin_sdk::ui::AssetItem::new("b.png", "b", "image")
                            .preview("b.png"),
                    ],
                    selected: Some("a.rhai".into()),
                    renaming: Some("A".into()),
                    footer: "Assets/a.rhai".into(),
                    ..Default::default()
                }),
            ),
            Ui::graph(Graph {
                id: "g".into(),
                nodes: vec![
                    GraphNode::new("a", "A", 0.0, 0.0).outputs(&["out"]),
                    GraphNode::new("b", "B", 220.0, 0.0).inputs(&["in"]),
                ],
                edges: vec![Edge {
                    from: "a".into(),
                    from_pin: "out".into(),
                    to: "b".into(),
                    to_pin: "in".into(),
                }],
                selected: Some("a".into()),
                height: 240.0,
            }),
        ]);
        // Two frames: layout, then a frame with no input.
        assert!(run(&tree, egui::RawInput::default()).is_empty());
        assert!(run(&tree, egui::RawInput::default()).is_empty());
    }

    /// The shortcuts of a frame show what asking every plugin every time
    /// would: sections left out are empty, kept trees are current, and
    /// panels cut short by the time limit catch up.
    #[test]
    fn saved_work_changes_nothing_on_screen() {
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let assets =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/orb-run");
        let mut app = crate::shell::build_with_wasm_plugins(
            &assets,
            Vec::new(),
            Vec::new(),
            None,
            Some(std::path::Path::new(&source)),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session
            .open(&assets.join("Scenes/orb-run-scripted.ascene"), &assets)
            .unwrap();
        // Beside meshes, bodies, sounds and scripts: a camera, a light, a
        // canvas with its event system and an empty object.
        for kind in ["camera", "point_light", "canvas", "empty"] {
            engine
                .invoke("project_session.add_object", json!({ "type": kind }))
                .unwrap();
        }
        let ids: Vec<u32> = {
            let session = engine.services().get::<ProjectSession>().unwrap();
            let nodes = &session.project().scene.nodes;
            (nodes[..12].iter().chain(&nodes[nodes.len() - 5..]))
                .map(|node| node.id)
                .collect()
        };
        let mut panels = WasmPanels::default();
        for id in ids {
            engine
                .invoke("project_session.select", json!({ "id": id }))
                .unwrap();
            panels.refresh(engine);
            for tool in TOOL_ROLES
                .iter()
                .filter(|tool| tool.kind == ToolKind::Section)
            {
                let context = engine
                    .observe(tool.context, json!({ "id": id }))
                    .unwrap_or(Value::Null);
                let asked = engine
                    .observe(
                        &format!("{}.ui_panel", tool.role),
                        json!({"panel": tool.panel, "context": context}),
                    )
                    .unwrap();
                let state = tools();
                let state = state.borrow();
                assert_eq!(
                    serde_json::to_value(state.active[tool.role].tree.as_deref().unwrap()).unwrap(),
                    serde_json::to_value(serde_json::from_value::<Ui>(asked).unwrap()).unwrap(),
                    "{} of object {id}",
                    tool.role
                );
            }
        }
        // Without time every changed tree waits; with it they catch up.
        engine
            .invoke("project_session.select", json!({"id": 1}))
            .unwrap();
        panels.refresh(engine);
        let shown = || {
            let state = tools();
            let state = state.borrow();
            serde_json::to_string(state.active[INSPECTOR_TOOL].tree.as_deref().unwrap()).unwrap()
        };
        let before = shown();
        let nothing = Some(std::time::Duration::ZERO);
        assert!(!panels.refresh_within(engine, nothing), "all current");
        engine
            .invoke(
                "project_session.set_transform",
                json!({"id": 1, "transform": {"translation": [7.25, 0.5, 0.0],
                    "rotation": [0.0, 0.0, 0.0], "scale": [1.0, 1.0, 1.0]}}),
            )
            .unwrap();
        assert!(panels.refresh_within(engine, nothing));
        assert_eq!(shown(), before);
        // An edit made in the Inspector shows at once.
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            "lock_scale".into(),
            json!(true),
        );
        assert!(panels.apply(engine));
        panels.refresh_within(engine, nothing);
        assert!(shown().contains("7.25"));
        assert!(!panels.refresh_within(engine, None));
        assert!(!panels.refresh_within(engine, nothing), "all current");
    }

    /// Frames between changes ask no panel; a selection shows at once and
    /// does not render the Hierarchy again; edits and the plugins' own
    /// state follow shortly.
    #[test]
    fn panels_are_asked_when_something_changed() {
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let assets =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/orb-run");
        let mut app = crate::shell::build_with_wasm_plugins(
            &assets,
            Vec::new(),
            Vec::new(),
            None,
            Some(std::path::Path::new(&source)),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session
            .open(&assets.join("Scenes/orb-run-scripted.ascene"), &assets)
            .unwrap();
        let budget = std::time::Duration::from_secs(5);
        let mut panels = WasmPanels::default();
        assert_eq!(panels.refresh_frame(engine, budget), None);
        let round = panels.round;
        let rendered = |panels: &WasmPanels| {
            let key = (HIERARCHY_TOOL.to_owned(), "hierarchy".to_owned(), None);
            panels.trees[&key].rendered
        };
        let first = rendered(&panels);
        // Nothing changed: the frame says when to look again.
        let wait = panels.refresh_frame(engine, budget).unwrap();
        assert!(wait <= ASK_INTERVAL);
        assert_eq!(panels.round, round);
        // Clicks on rows: one object, then up to another with Shift.
        let click = |panels: &mut WasmPanels, engine: &mut Engine, command: &str, input| {
            tool_event(PROJECT_COMMANDS, "", command.into(), input);
            assert!(panels.apply(engine));
            panels.refresh_frame(engine, budget);
        };
        click(&mut panels, engine, "select", json!({"id": 3}));
        let shown = || {
            let state = tools();
            let state = state.borrow();
            let tree = object_tree(state.active[HIERARCHY_TOOL].tree.as_deref().unwrap()).unwrap();
            (tree.selected.clone(), tree.selection.clone())
        };
        assert_eq!(shown(), (Some("3".into()), vec!["3".into()]));
        click(
            &mut panels,
            engine,
            "select_many",
            json!({"ids": [3, 4, 5]}),
        );
        assert_eq!(shown().1, ["3", "4", "5"]);
        assert_eq!(rendered(&panels), first, "not rendered for a selection");
        // A renamed object shows after a moment at most.
        engine
            .invoke("project_session.rename", json!({"id": 3, "name": "Comet"}))
            .unwrap();
        let wait = panels.refresh_frame(engine, budget);
        assert!(wait.is_some_and(|wait| wait <= TREE_INTERVAL));
        std::thread::sleep(TREE_INTERVAL);
        panels.refresh_frame(engine, budget);
        assert!(rendered(&panels) > first);
        // Out of time, every refresh still gets something done.
        for _ in 0..200 {
            let Some(wait) = panels.refresh_frame(engine, std::time::Duration::ZERO) else {
                break;
            };
            std::thread::sleep(wait);
        }
        assert!(panels.asked.as_ref().unwrap().2.is_none(), "all caught up");
    }

    /// A scene of 16000 objects, half of them under one group.
    fn huge_scene(root: &std::path::Path) -> PathBuf {
        let node = |id: u32, asset: &Value| {
            json!({"id": id, "name": format!("Cube {id}"),
                "parent": (id > 8000 && id <= 15_999).then_some(8000),
                "transform": {"translation": [id % 100, 0, id / 100], "rotation": [0, 0, 0], "scale": 1},
                "asset": asset})
        };
        let mut session = ProjectSession::new(root).unwrap();
        session.add_cube().unwrap();
        let mut file = serde_json::to_value(session.project()).unwrap();
        let count = 16_000;
        let asset = file["scene"]["nodes"][0]["asset"].take();
        let nodes: Vec<Value> = (1..=count).map(|id| node(id, &asset)).collect();
        file["scene"]["nodes"] = nodes.into();
        file["high_id"] = json!(count);
        file["empty_nodes"] = json!([]);
        file["rules"] = Value::Null;
        file.as_object_mut().unwrap().remove("surfaces");
        let path = root.join("Scenes/Huge.ascene");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string(&file).unwrap()).unwrap();
        path
    }

    /// Scenes of any size are listed, searched and grown.
    #[test]
    fn sixteen_thousand_objects_are_listed_searched_and_duplicated() {
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-huge-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(std::path::Path::new(&source)),
        )
        .unwrap();
        app.start().unwrap();
        let path = huge_scene(&root);
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session.open(&path, &root).unwrap();
        let mut panels = WasmPanels::default();
        let rows = |panels: &mut WasmPanels, engine: &Engine| {
            panels.refresh(engine);
            let state = tools();
            let state = state.borrow();
            for (role, active) in &state.active {
                assert!(active.tree.is_ok(), "{role}: {:?}", active.tree);
            }
            object_tree(state.active[HIERARCHY_TOOL].tree.as_deref().unwrap())
                .unwrap()
                .rows
                .clone()
        };
        let all = rows(&mut panels, engine);
        assert_eq!(all.len(), 16_000);
        assert_eq!(
            (all[7999].label.as_str(), all[7999].depth),
            ("Cube 8000", 0)
        );
        assert_eq!(
            (all[8000].label.as_str(), all[8000].depth),
            ("Cube 8001", 1)
        );
        assert_eq!(all.last().unwrap().label, "Cube 16000");
        let act = |panels: &mut WasmPanels, engine: &mut Engine, action: TreeAction| {
            let (action, value) = action.to_event("nodes");
            tool_event(HIERARCHY_TOOL, "hierarchy", action, value);
            assert!(panels.apply(engine));
            assert_eq!(panels.status, None);
        };
        act(&mut panels, engine, TreeAction::Toggle("8000".into()));
        assert_eq!(rows(&mut panels, engine).len(), 8001);
        act(&mut panels, engine, TreeAction::Filter("CUBE 1234".into()));
        let found = rows(&mut panels, engine);
        assert_eq!(found.len(), 11);
        assert!(found[0].label == "Cube 1234" && found.iter().all(|row| row.depth == 0));
        act(&mut panels, engine, TreeAction::Filter(String::new()));
        engine
            .invoke(
                "project_session.delete",
                json!({"ids": [16_000], "confirm": true}),
            )
            .ok();
        // The group with all in it once more, and one more object.
        engine
            .invoke("project_session.select", json!({"id": 8000}))
            .unwrap();
        let before = engine.services().get::<ProjectSession>().unwrap();
        let before = before.project().objects().count();
        engine
            .invoke("project_session.duplicate", json!({}))
            .unwrap();
        let count = |engine: &Engine| {
            let session = engine.services().get::<ProjectSession>().unwrap();
            session.project().objects().count()
        };
        assert_eq!(count(engine), before + 8000);
        engine
            .invoke("project_session.select", json!({"id": 5}))
            .unwrap();
        engine
            .invoke("project_session.duplicate", json!({}))
            .unwrap();
        assert_eq!(count(engine), before + 8001);
        assert!(rows(&mut panels, engine).len() > 8000);
        // Everything at once: Ctrl+A, then copy and paste one object.
        let menu = |engine: &mut Engine, action: &str| {
            let input = json!({ "action": action });
            engine.invoke("edit_tools.menu", input).unwrap()
        };
        menu(engine, "select_all");
        let chosen = engine.observe("project_session.selection", json!({}));
        let chosen = chosen.unwrap()["ids"].as_array().unwrap().len();
        assert_eq!(chosen, count(engine));
        let started = std::time::Instant::now();
        rows(&mut panels, engine);
        println!("a look at 16000 selected: {:?}", started.elapsed());
        assert_eq!(panels.status, None);
        // The Inspector moves them all, in one undo step.
        let moved = json!({"axis": 1, "value": 2.5});
        let panel = tool("inspector_view").unwrap();
        tool_event(panel.role, panel.panel, "m_translation".into(), moved);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let heights = |engine: &Engine| {
            let session = engine.services().get::<ProjectSession>().unwrap();
            let nodes = &session.project().scene.nodes;
            let raised = |node: &&axiom_scene::Node| node.transform.translation[1] == 2.5;
            nodes.iter().filter(raised).count()
        };
        assert_eq!(heights(engine), count(engine));
        engine.invoke("project_session.undo", json!({})).unwrap();
        assert_eq!(heights(engine), 0);
        app.advance(0.02).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Any object of a big scene can be put in a field of a section: the
    /// command lists them all, the plugin hears of the named ones only.
    #[test]
    fn a_section_offers_every_object_of_a_big_scene() {
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-offer-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(std::path::Path::new(&source)),
        )
        .unwrap();
        app.start().unwrap();
        let path = huge_scene(&root);
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session.open(&path, &root).unwrap();
        session.select(Some(5)).unwrap();
        for kind in ["button", "event_system"] {
            let (command, input) = match kind {
                "button" => ("add_ui_component", json!({"ids": [5], "kind": kind})),
                _ => ("add_event_component", json!({"ids": [5], "kind": kind})),
            };
            engine
                .invoke(&format!("project_session.{command}"), input)
                .unwrap();
        }
        let button = |engine: &Engine| {
            engine
                .observe("project_session.button", json!({"id": 5}))
                .unwrap()
        };
        let all = button(engine);
        let all = all["objects"].as_array().unwrap();
        assert_eq!(all.len(), 16_000);
        assert_eq!(all[15_999], json!({"id": 16_000, "name": "Cube 16000"}));
        let mut panels = WasmPanels::default();
        let started = std::time::Instant::now();
        panels.refresh(engine);
        println!(
            "first look at a button among 16000: {:?}",
            started.elapsed()
        );
        // The last object goes into the first field of each kind.
        fn field(tree: &Ui) -> Option<String> {
            let tree = serde_json::to_value(tree).unwrap();
            let mut open = vec![&tree];
            while let Some(value) = open.pop() {
                if value["type"] == "select" && value.get("objects").is_some() {
                    assert!(value["options"].as_array().unwrap().len() < 3);
                    return value["action"].as_str().map(str::to_owned);
                }
                match value {
                    Value::Array(items) => open.extend(items),
                    Value::Object(map) => open.extend(map.values()),
                    _ => {}
                }
            }
            None
        }
        for command in ["project_session.button", "project_session.event_system"] {
            let (role, active) = {
                let state = tools();
                let state = state.borrow();
                let role = TOOL_ROLES.iter().find(|tool| tool.context == command);
                let role = role.unwrap().role;
                (role, state.active[role].tree.clone().unwrap())
            };
            let action = field(&active).unwrap_or_else(|| panic!("{role}: {active:?}"));
            tool_event(
                role,
                tool(role).unwrap().panel,
                action,
                json!("Cube 16000 (16000)"),
            );
            assert!(panels.apply(engine));
            assert_eq!(panels.status, None, "{role}");
            panels.refresh(engine);
            let state = tools();
            let state = state.borrow();
            let shown = serde_json::to_string(&**state.active[role].tree.as_ref().unwrap());
            assert!(shown.unwrap().contains("Cube 16000 (16000)"), "{role}");
        }
        assert!(button(engine)["settings"].to_string().contains("16000"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A panel that breaks down shows why and can be started again; nothing
    /// else stops.
    #[test]
    fn a_broken_panel_shows_its_error_and_starts_again() {
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = PathBuf::from(source);
        let root = std::env::temp_dir().join(format!("axiom-broken-{}", std::process::id()));
        let plugins = root.join("plugins");
        // The Hierarchy with too little to work with, beside a sound tool.
        for name in ["hierarchy_tree", "console_basic"] {
            let (from, to) = (source.join(name), plugins.join(name));
            std::fs::create_dir_all(&to).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(from.join(file), to.join(file)).unwrap();
            }
        }
        let contracts = root.join("contracts");
        std::fs::create_dir_all(&contracts).unwrap();
        for file in std::fs::read_dir(source.join("../contracts")).unwrap() {
            let file = file.unwrap();
            std::fs::copy(file.path(), contracts.join(file.file_name())).unwrap();
        }
        let manifest = plugins.join("hierarchy_tree/axiom-plugin.json");
        let whole = std::fs::read_to_string(&manifest).unwrap();
        let mut starved: Value = serde_json::from_str(&whole).unwrap();
        starved["limits"] = json!({"fuel": 400_000});
        std::fs::write(&manifest, starved.to_string()).unwrap();
        for name in ["hierarchy_tree", "console_basic"] {
            axiom_wasm::approve(&plugins, name).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&plugins),
        )
        .unwrap();
        app.start().unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(app.engine());
        // More than it can read in one call.
        let long = TreeAction::Filter("cube ".repeat(100_000));
        let (action, value) = long.to_event("nodes");
        tool_event(HIERARCHY_TOOL, "hierarchy", action, value);
        assert!(panels.apply(app.engine_mut()));
        panels.status = None;
        for _ in 0..3 {
            panels.refresh(app.engine());
            app.advance(0.05).unwrap();
        }
        let host = app.engine().services().get::<WasmHost>().unwrap();
        let states: Vec<_> = host
            .status()
            .into_iter()
            .map(|p| (p.id, p.state, p.reason))
            .collect();
        let status = panels.status.take().unwrap_or_else(|| panic!("{states:?}"));
        assert!(
            status.contains("hierarchy_tree") && status.contains("fuel"),
            "{status}"
        );
        let shown = |role: &str| {
            let state = tools();
            let state = state.borrow();
            state.active[role].tree.clone()
        };
        assert!(shown(HIERARCHY_TOOL)
            .unwrap_err()
            .contains("fuel exhausted"));
        assert!(shown(CONSOLE_TOOL).is_ok());
        // The rest works: an object is added and the scene saved.
        let session = app
            .engine_mut()
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap();
        session.add_cube().unwrap();
        let saved = root.join("Kept.ascene");
        session.save_as(&saved).unwrap();
        assert!(saved.exists());
        // Its button: drawn beside the error, starts the plugin again.
        std::fs::write(&manifest, whole).unwrap();
        let click = |pressed: Option<bool>| {
            let at = egui::pos2(60.0, 92.0);
            let mut events = vec![egui::Event::PointerMoved(at)];
            events.extend(pressed.map(|pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }));
            events
        };
        let context = egui::Context::default();
        let mut found = false;
        for y in (0..300).step_by(6) {
            for pressed in [None, Some(true), Some(false)] {
                let mut events = click(pressed);
                for event in &mut events {
                    match event {
                        egui::Event::PointerMoved(at) => at.y = y as f32,
                        egui::Event::PointerButton { pos, .. } => pos.y = y as f32,
                        _ => {}
                    }
                }
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                };
                let _ = context.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, hierarchy_tab);
                });
            }
            if !tools().borrow().events.is_empty() {
                found = true;
                break;
            }
        }
        assert!(found, "a button to start it again");
        assert!(panels.apply(app.engine_mut()));
        assert_eq!(panels.status, None);
        panels.refresh(app.engine());
        assert!(shown(HIERARCHY_TOOL).is_ok());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// What a frame of the editor costs beside drawing. Run it in release:
    /// `AXIOM_TEST_PLUGINS=$PWD/plugins cargo test --release -p axiom-editor
    /// --features desktop --lib frame_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn frame_cost() {
        let source = std::path::PathBuf::from(std::env::var_os("AXIOM_TEST_PLUGINS").unwrap());
        let assets =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/orb-run");
        let mut app = crate::shell::build_with_wasm_plugins(
            &assets,
            Vec::new(),
            Vec::new(),
            None,
            Some(&source),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session
            .open(&assets.join("Scenes/orb-run-scripted.ascene"), &assets)
            .unwrap();
        let time = |label: &str, times: u32, run: &mut dyn FnMut()| {
            run();
            let start = std::time::Instant::now();
            for _ in 0..times {
                run();
            }
            let each = start.elapsed().as_secs_f64() * 1000.0 / f64::from(times);
            eprintln!("{label:<44} {each:8.3} ms");
        };
        let mut panels = WasmPanels::default();
        time("panels, nothing selected", 20, &mut || {
            panels.refresh(engine)
        });
        engine
            .invoke("project_session.select", json!({"id": 1}))
            .unwrap();
        time("panels, one object selected", 20, &mut || {
            panels.refresh(engine)
        });
        time("panels, all rendered again", 20, &mut || {
            panels.trees.clear();
            panels.refresh(engine);
        });
        let mut x = 0.0;
        time("a drag step (set_transform)", 20, &mut || {
            x += 0.01;
            let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
            let node = session.project().scene.nodes[0].clone();
            let mut transform = node.transform;
            transform.translation[0] = x;
            session.edit_node(node.id, node.name, transform).unwrap();
        });
        let mut worst = 0.0_f64;
        time("panels while dragging (3 ms budget)", 300, &mut || {
            x += 0.01;
            let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
            let node = session.project().scene.nodes[0].clone();
            let mut transform = node.transform;
            transform.translation[0] = x;
            session.edit_node(node.id, node.name, transform).unwrap();
            let frame = std::time::Instant::now();
            panels.refresh_within(engine, Some(std::time::Duration::from_millis(3)));
            worst = worst.max(frame.elapsed().as_secs_f64() * 1000.0);
        });
        eprintln!("{:<44} {worst:8.3} ms", "  the slowest of them");
        // Parts: contexts (native) and trees (plugins).
        let mut rows = Vec::new();
        for tool in &TOOL_ROLES {
            let input = match tool.kind {
                ToolKind::Section => json!({"id": 1}),
                ToolKind::Tab => json!({}),
                _ => continue,
            };
            let start = std::time::Instant::now();
            for _ in 0..5 {
                let _ = engine.observe(tool.context, input.clone());
            }
            let context_ms = start.elapsed().as_secs_f64() * 200.0;
            let context = engine.observe(tool.context, input).unwrap_or(Value::Null);
            let size = context.to_string().len();
            let start = std::time::Instant::now();
            for _ in 0..5 {
                let _ = engine.observe(
                    &format!("{}.ui_panel", tool.role),
                    json!({"panel": tool.panel, "context": context}),
                );
            }
            let tree_ms = start.elapsed().as_secs_f64() * 200.0;
            rows.push((tree_ms + context_ms, tool.role, context_ms, tree_ms, size));
        }
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        let context: f64 = rows.iter().map(|row| row.2).sum();
        let tree: f64 = rows.iter().map(|row| row.3).sum();
        eprintln!("contexts {context:.2} ms, trees {tree:.2} ms");
        for (_, role, context, tree, size) in rows.iter().take(14) {
            eprintln!("  {role:<36} {context:7.3} {tree:7.3} ms  {size} bytes");
        }
    }

    /// Write `text` to a page of the wiki, or check that it is there.
    fn wiki_page(name: &str, text: &str) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../wiki")
            .join(name);
        if std::env::var_os("AXIOM_WRITE_WIKI").is_some() {
            std::fs::write(&path, text).unwrap();
            return;
        }
        let known = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            known == text,
            "wiki/{name} is out of date: run the tests with AXIOM_WRITE_WIKI=1"
        );
    }

    fn wiki_language() -> Language {
        crate::i18n::language().unwrap_or_default()
    }

    /// The words of a generated wiki page in the language set now.
    fn wiki_word<'a>(russian: &'a str, english: &'a str) -> &'a str {
        match wiki_language() {
            Language::Russian => russian,
            Language::English => english,
        }
    }

    /// The first lines of a generated page: who makes it and the switch to
    /// the same page in the other language.
    fn wiki_start(test: &str, russian: &str, english: &str) -> String {
        match wiki_language() {
            Language::Russian => format!(
                "<!-- Создано из кода тестом {test}. Не правьте вручную. -->\n\
                 **Русский** · [[English|{english}]]\n\n"
            ),
            Language::English => format!(
                "<!-- Made from the code by the test {test}. Do not edit by hand. -->\n\
                 [[Русский|{russian}]] · **English**\n\n"
            ),
        }
    }

    /// Where the page of a group of components is, in the language set now.
    fn group_page(group: &str) -> String {
        let name = t(group).replace(' ', "-");
        format!("{}-{name}", wiki_word("Компоненты", "Components"))
    }

    fn page_head(group: &str) -> String {
        let now = wiki_language();
        crate::i18n::set_language(Language::Russian, None);
        let russian = group_page(group);
        crate::i18n::set_language(Language::English, None);
        let english = group_page(group);
        crate::i18n::set_language(now, None);
        let start = wiki_start("wiki_describes_every_component", &russian, &english);
        let name = t(group);
        let inside = matches!(group, "UI" | "Макет");
        match now {
            Language::Russian => format!(
                "{start}Компоненты из **Добавить компонент › {name}**. Под названием — имя в Unity и в английском редакторе. Значения в таблицах — те, что стоят сразу после добавления.\n{}",
                if inside {
                    "\nДействуют только на объектах внутри холста: **Добавить объект › Интерфейс › Холст**.\n"
                } else {
                    ""
                }
            ),
            Language::English => format!(
                "{start}Components from **Add Component › {name}**. The values in the tables are those a component has when it is added.\n{}",
                if inside {
                    "\nThey work only on objects inside a canvas: **Add Object › UI › Canvas**.\n"
                } else {
                    ""
                }
            ),
        }
    }

    /// Text the wiki shows as it is: no links or HTML.
    fn plain(text: &str) -> String {
        text.replace("[[", "[ [")
            .replace("]]", "] ]")
            .replace('<', "&lt;")
    }

    /// One row per field of a section: (name, control, value when added).
    fn describe_fields(
        tree: &Ui,
        label: &str,
        rows: &mut Vec<[String; 3]>,
        hints: &mut Vec<String>,
    ) {
        let cell = |text: &str| plain(&t(text)).replace('|', "\\|").replace('\n', " ");
        let round = |v: f64| {
            let text = format!("{v:.3}");
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        };
        let mut row = |own: &str, kind: String, value: String| {
            let name = match (label.is_empty(), own.is_empty()) {
                (false, false) => format!("{}: {}", t(label), t(own)),
                (true, _) => own.to_owned(),
                (false, true) => label.to_owned(),
            };
            if !name.is_empty() {
                rows.push([cell(&name), cell(&kind), cell(&value)]);
            }
        };
        match tree {
            Ui::Column { children } | Ui::Row { children } => {
                for child in children {
                    describe_fields(child, label, rows, hints);
                }
            }
            Ui::Component { children, .. } => {
                for child in children {
                    describe_fields(child, "", rows, hints);
                }
            }
            Ui::Property { text, children } => {
                let before = rows.len();
                for child in children {
                    describe_fields(child, text, rows, hints);
                }
                // A property of two and more controls is one field.
                if rows.len() == before {
                    if let Some(Ui::Label { text: value }) = children.first() {
                        rows.push([
                            cell(text),
                            wiki_word("показывается", "shown").into(),
                            cell(value),
                        ]);
                    }
                }
            }
            // Said once at the top of the page instead.
            Ui::Hint { text } if text.starts_with("Объект не внутри холста") => {
            }
            Ui::Hint { text } => hints.push(plain(&t(text))),
            Ui::Checkbox { text, value, .. } => row(
                text,
                wiki_word("галочка", "checkbox").into(),
                if *value {
                    wiki_word("включена", "on")
                } else {
                    wiki_word("выключена", "off")
                }
                .into(),
            ),
            Ui::Slider {
                text,
                value,
                min,
                max,
                ..
            } => row(
                text,
                match wiki_language() {
                    Language::Russian => format!("число от {} до {}", round(*min), round(*max)),
                    Language::English => format!("number from {} to {}", round(*min), round(*max)),
                },
                round(*value),
            ),
            Ui::Number { text, value, .. } => {
                row(text, wiki_word("число", "number").into(), round(*value))
            }
            Ui::Vector { values, .. } => row(
                "",
                format!("{} {}", wiki_word("вектор из", "vector of"), values.len()),
                values
                    .iter()
                    .map(|v| round(*v))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            Ui::Color { text, value, .. } => row(
                text,
                wiki_word("цвет", "colour").into(),
                value
                    .iter()
                    .map(|v| round(f64::from(*v)))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            Ui::Select {
                text,
                value,
                options,
                objects,
                ..
            } => {
                // Long lists are the project's files and objects.
                let named = objects.is_some()
                    || options.iter().any(|option| {
                        option.contains(" #") || option.ends_with("(1)") || option.ends_with("(2)")
                    });
                let kind = if options.len() <= 12 && options.len() > 1 && !named {
                    {
                        let options: Vec<_> = options.iter().map(|option| t(option)).collect();
                        format!("{}: {}", wiki_word("выбор", "choice"), options.join(", "))
                    }
                } else {
                    wiki_word("выбор из списка", "choice from a list").into()
                };
                row(text, kind, value.clone());
            }
            Ui::TextInput { text, value, .. } | Ui::TextArea { text, value, .. } => {
                row(text, wiki_word("текст", "text").into(), value.clone())
            }
            _ => {}
        }
    }

    /// Everything a tree shows (not ids, actions and values of fields).
    fn texts(tree: &Value, seen: &mut std::collections::BTreeSet<String>) {
        match tree {
            Value::Array(items) => items.iter().for_each(|item| texts(item, seen)),
            Value::Object(map) => {
                for (key, value) in map {
                    match (key.as_str(), value) {
                        ("text" | "title" | "label" | "tooltip" | "hint", Value::String(text)) => {
                            seen.insert(text.clone());
                        }
                        ("options", Value::Array(options)) => seen.extend(
                            options
                                .iter()
                                .filter_map(|option| Some(option.as_str()?.to_owned())),
                        ),
                        _ => texts(value, seen),
                    }
                }
            }
            _ => {}
        }
    }

    /// Each text is Russian in the Russian editor and English in the
    /// English one.
    fn check_languages(seen: &std::collections::BTreeSet<String>) {
        let cyrillic = |text: &str| text.chars().any(|c| ('А'..='я').contains(&c));
        let latin = |text: &str| text.chars().filter(char::is_ascii_alphabetic).count() > 2;
        // Objects of the scene, names in code and what has no translation.
        let same = |text: &str| {
            [
                "XYZ", "XZY", "YXZ", "YZX", "ZXY", "ZYX", "DPI", "PIN", "HDR", "WGSL",
            ]
            .contains(&text)
                || ["fire", "jump", "move_x", "move_z"].contains(&text)
                || text.contains(" #")
                || text.starts_with("Option ")
                || text.starts_with("Scripts/")
                || text
                    .rsplit_once(" (")
                    .is_some_and(|(_, id)| id.trim_end_matches(')').parse::<u32>().is_ok())
        };
        let mut wrong = Vec::new();
        for text in seen.iter().filter(|text| !same(text)) {
            crate::i18n::set_language(Language::English, None);
            if cyrillic(&t(text)) {
                wrong.push(format!("English: {text}"));
            }
            crate::i18n::set_language(Language::Russian, None);
            if latin(&t(text)) && !cyrillic(&t(text)) {
                wrong.push(format!("Russian: {text}"));
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
        assert!(seen.len() > 500, "{} texts", seen.len());
    }

    /// The wiki's component pages come from the plugins themselves: what
    /// each Inspector section shows for a component just added.
    #[test]
    fn wiki_describes_every_component() {
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-wiki-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(std::path::Path::new(&source)),
        )
        .unwrap();
        crate::i18n::set_language(Language::Russian, None);
        let mut seen = std::collections::BTreeSet::new();
        let engine = app.engine_mut();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let mut parts: Vec<(String, String, String, Value)> = component_entries()
            .into_iter()
            .map(|(namespace, entry, group)| {
                (group, entry.label.clone(), namespace, json!(entry.action))
            })
            .collect();
        for (group, label, role, command) in [
            ("Аудио", "Audio Source", AUDIO_TOOL, "add_audio"),
            (
                "Эффекты",
                "Particle System",
                PARTICLES_TOOL,
                "add_particles",
            ),
            ("Разное", "Animator", ANIMATOR_TOOL, "add_animator"),
        ] {
            parts.push((
                group.into(),
                label.into(),
                role.into(),
                json!({"command": command}),
            ));
        }
        parts.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        parts.dedup_by(|a, b| (&a.0, &a.1) == (&b.0, &b.1));
        // (group, name, what it was added to, its id, its section)
        let mut shown: Vec<(&str, &str, &str, u32, Option<Ui>)> = Vec::new();
        let mut failures = Vec::new();
        for (group, label, namespace, action) in &parts {
            // On a mesh, else on an empty object, a Canvas or a camera.
            let mut found = None;
            let mut reason = String::new();
            for kind in ["cube", "empty", "canvas", "camera", "terrain"] {
                while engine
                    .invoke("project_session.undo", json!({}))
                    .is_ok_and(|report| report["changed"] == true)
                {}
                engine
                    .invoke(
                        "project_session.add_object",
                        json!({ "type": if kind == "terrain" { "empty" } else { kind } }),
                    )
                    .unwrap();
                let id = engine
                    .services()
                    .get::<ProjectSession>()
                    .and_then(ProjectSession::selected)
                    .unwrap();
                if kind == "terrain" {
                    engine
                        .invoke("terrain_section.menu", json!({ "action": "add" }))
                        .unwrap();
                }
                let added = match action["command"].as_str() {
                    Some(command) => {
                        engine.invoke(&format!("project_session.{command}"), json!({ "id": id }))
                    }
                    None => {
                        engine.invoke(&format!("{namespace}.menu"), json!({ "action": action }))
                    }
                };
                if let Err(error) = added {
                    reason = error.0;
                    continue;
                }
                // The section that shows it: named like the component.
                let trees: Vec<(&str, Ui)> = TOOL_ROLES
                    .iter()
                    .filter(|tool| tool.kind == ToolKind::Section)
                    .filter(|tool| {
                        section_shared(
                            engine.services().get::<ProjectSession>().unwrap(),
                            tool.role,
                            &[id],
                        )
                    })
                    .filter_map(|tool| {
                        let context = engine.observe(tool.context, json!({ "id": id })).ok()?;
                        let tree = engine
                            .observe(
                                &format!("{}.ui_panel", tool.role),
                                json!({"panel": tool.panel, "context": context}),
                            )
                            .ok()?;
                        Some((tool.role, serde_json::from_value(tree).ok()?))
                    })
                    .collect();
                found = trees
                    .iter()
                    .find(|(role, _)| role == namespace)
                    .or_else(|| {
                        trees.iter().find(|(_, tree)| {
                            serde_json::to_string(tree)
                                .unwrap()
                                .contains(&format!("\"title\":\"{label}"))
                        })
                    })
                    .map(|(_, tree)| (kind, id, tree.clone()));
                if found.is_some() {
                    break;
                }
                reason = "no section shows it".into();
            }
            let Some((kind, id, tree)) = found else {
                if label == "Skinned Mesh Renderer" {
                    // Needs a model with bones, which this test has not.
                    shown.push((group, label, "", 0, None));
                } else {
                    failures.push(format!("{group} / {label}: {reason}"));
                }
                continue;
            };
            texts(&serde_json::to_value(&tree).unwrap(), &mut seen);
            seen.extend([group.clone(), label.clone()]);
            shown.push((group, label, kind, id, Some(tree)));
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
        check_languages(&seen);
        for (language, folder) in [(Language::Russian, "ru"), (Language::English, "en")] {
            crate::i18n::set_language(language, None);
            write_component_pages(folder, &mut shown);
        }
        crate::i18n::set_language(Language::Russian, None);
    }

    /// The pages of all groups of components and their index, in the
    /// language set now.
    fn write_component_pages(folder: &str, shown: &mut [(&str, &str, &str, u32, Option<Ui>)]) {
        shown.sort_by_key(|part| (t(part.0), t(part.1)));
        let mut pages: BTreeMap<&str, String> = BTreeMap::new();
        let mut index = String::new();
        for (group, label, kind, id, tree) in shown.iter() {
            let page = pages.entry(group).or_insert_with(|| {
                index.push_str(&format!("\n### [[{}|{}]]\n\n", t(group), group_page(group)));
                page_head(group)
            });
            let name = t(label);
            if name == *label {
                index.push_str(&format!("- {name}\n"));
                page.push_str(&format!("\n## {name}\n\n"));
            } else {
                index.push_str(&format!("- {name} ({label})\n"));
                page.push_str(&format!("\n## {name}\n\n*{label}*\n\n"));
            }
            let Some(tree) = tree else {
                page.push_str(wiki_word(
                    "Рисует меш, который гнут кости. Появляется сам, когда вы бросаете в сцену модель с костями (FBX, glTF); на обычный куб его добавить нельзя.\n",
                    "Draws a mesh bent by bones. It comes by itself when you drop a model with bones (FBX, glTF) into the scene; it cannot be added to a plain cube.\n",
                ));
                continue;
            };
            let (mut rows, mut hints) = (Vec::new(), Vec::new());
            describe_fields(tree, "", &mut rows, &mut hints);
            for hint in &hints {
                page.push_str(&format!("{}\n\n", hint.replace(&format!("/{id}"), "")));
            }
            let on = match *kind {
                "cube" => None,
                "empty" => Some(("объект без меша", "an object without a mesh")),
                "canvas" => Some(("объект «Холст»", "a Canvas object")),
                "terrain" => Some((
                    "объект с компонентом «Ландшафт»",
                    "an object with a Terrain",
                )),
                _ => Some(("объект с камерой", "an object with a camera")),
            };
            if let Some((russian, english)) = on {
                page.push_str(&format!(
                    "*{} {}.*\n\n",
                    wiki_word("Добавляется на", "Goes on"),
                    wiki_word(russian, english)
                ));
            }
            if rows.is_empty() {
                page.push_str(wiki_word(
                    "Полей для настройки нет.\n",
                    "It has no settings.\n",
                ));
            } else {
                page.push_str(wiki_word(
                    "| Поле | Что это | Сначала |\n| --- | --- | --- |\n",
                    "| Field | What it is | At first |\n| --- | --- | --- |\n",
                ));
                for [name, kind, value] in &rows {
                    page.push_str(&format!("| {name} | {kind} | {value} |\n"));
                }
            }
        }
        for (group, text) in pages {
            wiki_page(&format!("{folder}/{}.md", group_page(group)), &text);
        }
        let start = wiki_start("wiki_describes_every_component", "Компоненты", "Components");
        wiki_page(
            &format!("{folder}/{}.md", wiki_word("Компоненты", "Components")),
            &format!(
                "{start}{}\n{index}",
                wiki_word(
                    "Компонент даёт объекту одну способность: рисоваться, сталкиваться, звучать. Добавляются кнопкой **Добавить компонент** внизу инспектора. Каждый пункт здесь — отдельный плагин в папке `plugins/`.\n\n\
                     Одинаковых компонентов на объекте может быть несколько (два коллайдера, три звука), кроме тех, что описывают объект целиком: «Физическое тело», «Камера», «Аниматор», «Холст», «Кнопка» и подобных. Скрипт обращается к первому.\n\n\
                     Разные компоненты можно соединять как угодно: камера, свет, звук и «Физическое тело» встанут на один куб. Когда двое двигают одно и то же, порядок такой:\n\n\
                     - «Контроллер персонажа» двигает объект сам. «Физическое тело» рядом с ним не падает и не отлетает, а свои коллайдеры идут вместе с персонажем и ему не мешают.\n\
                     - «Аниматор» главнее «Анимации»: кость, которую двигает клип аниматора, его. Остальные кости и время, пока аниматор ничего не играет, достаются «Анимации».\n\
                     - Агент навигации не обходит собственное препятствие, другие агенты обходят.\n\
                     - «Коллайдер меша» и «Ткань» без меша ничего не делают, инспектор пишет «Нет меша».\n\
                     - Ландшафт рядом с другим мешем хранится на скрытом узле объекта, рисуются оба.\n\n\
                     Вместе не ставятся: «Контроллер персонажа» и «Сочленённое тело» (Articulation Body); две раскладки, два рисунка или два элемента управления интерфейса на одном объекте; вторая «Система событий» в сцене.",
                    "A component gives an object one ability: to be drawn, to collide, to sound. They are added with the **Add Component** button at the bottom of the Inspector. Each one here is a plugin of its own in the `plugins/` folder.\n\n\
                     An object can have several components of one kind (two colliders, three sounds), except those that describe the whole object: Rigidbody, Camera, Animator, Canvas, Button and the like. A script works with the first one.\n\n\
                     Different components go together in any way: a camera, a light, a sound and a Rigidbody fit on one cube. When two of them move the same thing, the order is this:\n\n\
                     - A Character Controller moves the object itself. A Rigidbody beside it neither falls nor is thrown, and its own colliders go with the character and are not in its way.\n\
                     - An Animator goes before an Animation: a bone that the Animator's clip moves is the Animator's. The other bones, and the time when the Animator plays nothing, are the Animation's.\n\
                     - A NavMesh Agent does not go around its own obstacle; other agents do.\n\
                     - A Mesh Collider and a Cloth without a mesh do nothing, and the Inspector says «No mesh».\n\
                     - A Terrain beside another mesh is kept on a hidden node of the object; both are drawn.\n\n\
                     These do not go together: a Character Controller and an Articulation Body; two layout groups, two graphics or two controls of the interface on one object; a second Event System in a scene.",
                )
            ),
        );
    }

    /// The wiki's list of commands is the editor's.
    #[test]
    fn wiki_lists_every_command() {
        let root = std::env::temp_dir().join(format!("axiom-wiki-calls-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let app = crate::shell::build_with_wasm_plugins(&root, Vec::new(), Vec::new(), None, None)
            .unwrap();
        let mut commands: Vec<_> = app
            .engine()
            .services()
            .commands()
            .into_iter()
            .filter(|command| command.name.starts_with("project_session."))
            .collect();
        commands.sort_by(|a, b| a.name.cmp(&b.name));
        for (language, page) in [
            (Language::Russian, "ru/Команды-редактора.md"),
            (Language::English, "en/Editor-Commands.md"),
        ] {
            crate::i18n::set_language(language, None);
            let mut text = wiki_start(
                "wiki_lists_every_command",
                "Команды-редактора",
                "Editor-Commands",
            );
            text.push_str(wiki_word(
            "Всё, что умеет редактор, — это команды. Ими пользуются окна редактора, плагины и внешние программы, поэтому любое действие мышью можно повторить командой. Как их вызывать, написано в [[Свой плагин|Свой-плагин]].\n\n\
             **Чтение** ничего не меняет, **изменение** попадает в отмену (Ctrl+Z). Описания на английском, потому что их читают и программы.\n",
            "Everything the editor can do is a command. The editor's windows, plugins and outside programs all use them, so any action of the mouse can be repeated by a command. How to call them is told in [[Your Own Plugin|Your-Own-Plugin]].\n\n\
             **Read** changes nothing, **change** can be undone (Ctrl+Z).\n",
        ));
            for command in &commands {
                let name = command.name.trim_start_matches("project_session.");
                let access = match command.access {
                    axiom_core::CommandAccess::Read => wiki_word("чтение", "read"),
                    axiom_core::CommandAccess::Write => wiki_word("изменение", "change"),
                };
                text.push_str(&format!(
                    "\n### {name}\n\n*{access}* — {}\n",
                    plain(&command.description)
                ));
                let required: Vec<&str> = command.input_schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let fields: Vec<String> = command.input_schema["properties"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, schema)| {
                        let kind = match &schema["type"] {
                            Value::String(kind) => kind.clone(),
                            Value::Array(kinds) => kinds
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" / "),
                            _ => schema["enum"]
                                .as_array()
                                .map(|values| {
                                    values
                                        .iter()
                                        .map(|value| value.to_string())
                                        .collect::<Vec<_>>()
                                        .join(" / ")
                                })
                                .unwrap_or_else(|| wiki_word("любое", "any").into()),
                        };
                        let mark = if required.contains(&name.as_str()) {
                            ""
                        } else {
                            wiki_word(", можно не указывать", ", optional")
                        };
                        format!("`{name}` ({kind}{mark})")
                    })
                    .collect();
                if !fields.is_empty() {
                    text.push_str(&format!(
                        "\n{}: {}.\n",
                        wiki_word("Вход", "Input"),
                        fields.join(", ")
                    ));
                }
            }
            wiki_page(page, &text);
        }
        crate::i18n::set_language(Language::Russian, None);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Every kind an object may repeat has a section for each component,
    /// with the plugins that already edit one of them.
    #[test]
    fn further_components_are_added_shown_edited_and_removed() {
        use axiom_project::Repeatable;
        let project = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .clone()
        };
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-repeat-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        // (plugin, the kind it adds)
        let effect = |name: &str| {
            Repeatable::effect(axiom_project::EffectKind::parse(name).expect(name)).expect(name)
        };
        let physics = |name: &str| {
            Repeatable::physics(axiom_project::PhysicsKind::parse(name).expect(name)).expect(name)
        };
        let constraint = |name: &str| {
            Repeatable::constraint(axiom_project::ConstraintKind::parse(name).expect(name))
        };
        let nav = |name: &str| {
            Repeatable::navigation(axiom_project::NavComponentKind::parse(name).expect(name))
                .expect(name)
        };
        let ui = |name: &str| {
            Repeatable::ui(axiom_project::UiComponentKind::parse(name).expect(name)).expect(name)
        };
        let cases = [
            ("box_collider", Repeatable::Collider),
            ("halo_basic", effect("halo")),
            ("lens_flare_basic", effect("lens_flare")),
            ("line_renderer", effect("line_renderer")),
            ("trail_renderer", effect("trail_renderer")),
            ("projector_basic", effect("projector")),
            ("visual_effect", effect("visual_effect")),
            ("billboard_renderer", effect("billboard_renderer")),
            ("sprite_shape_renderer", effect("sprite_shape_renderer")),
            ("sprite_mask", effect("sprite_mask")),
            ("sprite_renderer", effect("sprite_renderer")),
            ("text_mesh", effect("text_mesh")),
            (
                "particle_system_force_field",
                effect("particle_system_force_field"),
            ),
            ("wind_zone", effect("wind_zone")),
            ("volume", effect("volume")),
            ("video_player", effect("video_player")),
            ("playable_director", effect("playable_director")),
            ("ui_document", effect("ui_document")),
            ("light_probe_group", effect("light_probe_group")),
            (
                "light_probe_proxy_volume",
                effect("light_probe_proxy_volume"),
            ),
            ("occlusion_area", effect("occlusion_area")),
            ("occlusion_portal", effect("occlusion_portal")),
            ("reflection_probe", effect("reflection_probe")),
            ("decal_projector", effect("decal_projector")),
            ("fixed_joint", physics("fixed_joint")),
            ("hinge_joint", physics("hinge_joint")),
            ("spring_joint", physics("spring_joint")),
            ("character_joint", physics("character_joint")),
            ("configurable_joint", physics("configurable_joint")),
            ("constant_force", physics("constant_force")),
            ("aim_constraint", constraint("aim_constraint")),
            ("look_at_constraint", constraint("look_at_constraint")),
            ("parent_constraint", constraint("parent_constraint")),
            ("position_constraint", constraint("position_constraint")),
            ("rotation_constraint", constraint("rotation_constraint")),
            ("scale_constraint", constraint("scale_constraint")),
            ("nav_mesh_obstacle", nav("nav_mesh_obstacle")),
            ("off_mesh_link", nav("off_mesh_link")),
            ("ui_shadow", ui("shadow")),
            ("ui_outline", ui("outline")),
        ];
        let sections = [
            "audio_basic",
            "particles_basic",
            "light_basic",
            "inspector_basic",
        ];
        let single = ["event_trigger", "sorting_group"];
        for id in cases
            .iter()
            .map(|(id, _)| *id)
            .chain(sections)
            .chain(single)
        {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let id = session.add_cube().unwrap();
        session.select(Some(id)).unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries = component_entries();
        let nodes = |engine: &axiom_core::Engine| {
            let input = json!({});
            let list = engine.observe("project_session.nodes", input).unwrap();
            list["nodes"].as_array().unwrap().len()
        };
        let mut count = 0;
        for (plugin, kind) in cases {
            let (namespace, entry, _) = entries
                .iter()
                .find(|(namespace, _, _)| {
                    namespace.ends_with(plugin) || {
                        let role = panels
                            .plugins
                            .iter()
                            .find(|status| status.id == plugin)
                            .map(|status| status.namespace.clone());
                        role.as_deref() == Some(namespace.as_str())
                    }
                })
                .unwrap_or_else(|| panic!("{plugin} adds a component"));
            for _ in 0..2 {
                run_component_entry(namespace, entry);
                assert!(panels.apply(engine), "{plugin}");
                assert_eq!(panels.status, None, "{plugin}");
            }
            count += 1;
            let current = project(engine);
            assert!(current.has_component(id, kind), "{plugin}");
            assert_eq!(current.extras.len(), count, "{plugin}");
            // The second one is one undo step.
            let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
            session.undo().unwrap();
            assert_eq!(session.project().extras.len(), count - 1, "{plugin}");
            session.redo().unwrap();
            assert_eq!(nodes(engine), 1, "component nodes are not objects");
        }
        for call in ["add_audio", "add_audio", "add_particles", "add_particles"] {
            engine
                .invoke(&format!("project_session.{call}"), json!({ "id": id }))
                .unwrap();
            count += 1;
        }
        count -= 2;
        panels.refresh(engine);
        let current = project(engine);
        assert_eq!(current.extras.len(), count);
        {
            let state = tools();
            let state = state.borrow();
            for (&node, extra) in &current.extras {
                let drawn: Vec<_> = state
                    .repeated
                    .iter()
                    .filter(|(_, tool)| tool.subject == Some(node))
                    .filter(|(_, tool)| {
                        serde_json::to_string(tool.tree.as_deref().unwrap())
                            .unwrap()
                            .contains(&format!("/{node}"))
                    })
                    .map(|(role, _)| *role)
                    .collect();
                assert_eq!(
                    drawn.len(),
                    1,
                    "{:?} is shown once: {drawn:?}",
                    extra.component
                );
            }
        }
        // Each section edits and removes its own component.
        let box_node = current
            .extras
            .iter()
            .find(|(_, extra)| extra.component == Repeatable::Collider)
            .map(|(&node, _)| node)
            .unwrap();
        tool_event(
            BOX_COLLIDER_TOOL,
            "section",
            format!("center/{box_node}/1"),
            json!(2.0),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let edited = project(engine);
        assert_eq!(edited.collider(box_node).unwrap().collider.center[1], 2.0);
        assert_ne!(edited.collider(id).unwrap().collider.center[1], 2.0);
        assert!(
            edited.collider(id).unwrap().dynamic,
            "the joints' Rigidbody"
        );
        // Without its first collider the object keeps the Rigidbody and
        // takes the next collider.
        for action in ["remove", "confirm_remove"] {
            tool_event(
                BOX_COLLIDER_TOOL,
                "section",
                format!("{action}/{id}"),
                Value::Null,
            );
        }
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let edited = project(engine);
        let first = edited.collider(id).unwrap();
        assert!(first.dynamic && first.collider.center[1] == 2.0);
        assert_eq!(edited.extras.len(), count - 1);
        assert!(!edited.extras.contains_key(&box_node));
        // The game starts with all of them, and components that describe
        // the object as a whole stay single.
        edited.validated_scene().unwrap();
        for plugin in single {
            let namespace = panels
                .plugins
                .iter()
                .find(|status| status.id == plugin)
                .unwrap()
                .namespace
                .clone();
            let (_, entry, _) = entries
                .iter()
                .find(|(known, _, _)| *known == namespace)
                .unwrap();
            run_component_entry(&namespace, entry);
            panels.apply(engine);
            assert_eq!(panels.status, None, "{plugin}");
            run_component_entry(&namespace, entry);
            panels.apply(engine);
            let status = panels.status.take().expect("refused");
            assert!(status.contains("already has"), "{plugin}: {status}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    fn tool_event(role: &str, panel: &str, action: String, value: Value) {
        tools().borrow_mut().events.push((
            PanelKey {
                namespace: role.into(),
                id: panel.into(),
            },
            action,
            value,
        ));
    }

    /// End-to-end with real modules: set AXIOM_TEST_PLUGINS to a directory
    /// with the installed editor tool plugins (CI builds them in plugins/).
    #[test]
    fn wasm_tools_replace_native_views_and_edit_the_project() {
        use crate::object_catalog::ObjectType;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-tools-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        for id in [
            "hierarchy_tree",
            "inspector_basic",
            "project_browser",
            "camera_basic",
            "box_collider",
            "script_basic",
            "material_basic",
            "console_basic",
            "edit_tools",
            "lighting_basic",
            "light_basic",
            "audio_basic",
            "prefab_basic",
            "rigidbody_basic",
            "player_input",
            "asset_inspector",
            "particles_basic",
            "object_catalog",
        ] {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        std::fs::write(root.join("notes.txt"), "hello").unwrap();
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let car = session.add_cube().unwrap();
        let wheel = session.add_cube().unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let camera = session.add_object(request, ObjectType::Camera).unwrap();
        session.select(Some(car)).unwrap();

        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        // Tool panels live in their tabs; only extension panels (Lighting)
        // are offered as extra tabs.
        assert_eq!(
            panels
                .available
                .iter()
                .map(|(key, title)| (key.namespace.as_str(), title.as_str()))
                .collect::<Vec<_>>(),
            [
                ("lighting_basic", "Освещение"),
                ("player_input", "Player Input")
            ]
        );
        {
            let shared = tools();
            let state = shared.borrow();
            for (role, provider) in [
                (HIERARCHY_TOOL, "hierarchy_tree"),
                (INSPECTOR_TOOL, "inspector_basic"),
                (EXPLORER_TOOL, "project_browser"),
            ] {
                let active = state
                    .active
                    .get(role)
                    .unwrap_or_else(|| panic!("{role} inactive"));
                assert_eq!(active.provider, provider);
                assert!(active.tree.is_ok(), "{role}: {:?}", active.tree);
            }
            let Ok(Ui::Column { children }) = state.active[HIERARCHY_TOOL].tree.as_deref() else {
                panic!("hierarchy tree")
            };
            let Ui::Tree(rows) = &children[0] else {
                panic!("tree")
            };
            assert_eq!(rows.rows.len(), 3);
        }
        {
            let shared = tools();
            let state = shared.borrow();
            assert_eq!(state.providers[HIERARCHY_TOOL], "hierarchy_tree");
            assert_eq!(state.providers[BOX_COLLIDER_TOOL], "box_collider");
        }

        // Every tool tab draws its WASM provider.
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for role in [HIERARCHY_TOOL, INSPECTOR_TOOL, EXPLORER_TOOL] {
                    assert!(draw_tool(ui, role, None), "{role}");
                }
            });
        });

        // Hierarchy: drag the wheel under the car.
        let (action, value) = TreeAction::Move {
            id: wheel.to_string(),
            parent: Some(car.to_string()),
        }
        .to_event("nodes");
        tool_event(HIERARCHY_TOOL, "hierarchy", action, value);
        // Inspector: move the car up.
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            format!("translation/{car}/1"),
            json!(2.5),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        let node = |id: u32| {
            session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap()
                .clone()
        };
        assert_eq!(node(wheel).parent, Some(car));
        assert_eq!(node(car).transform.translation[1], 2.5);

        // Camera section: only for the selected object.
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(camera))
            .unwrap();
        panels.refresh(engine);
        assert_eq!(tools().borrow().active[CAMERA_TOOL].subject, Some(camera));
        tool_event(CAMERA_TOOL, "section", format!("fov/{camera}"), json!(80.0));
        // Explorer: select a resource.
        let (action, value) = AssetsAction::Select(Some("notes.txt".into())).to_event("files");
        tool_event(EXPLORER_TOOL, "explorer", action, value);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert_eq!(
            session.project().cameras.components[&camera].fov_degrees,
            80.0
        );
        assert_eq!(
            session.selected_file().unwrap().relative_path,
            std::path::PathBuf::from("notes.txt")
        );

        // Explorer: create a folder (inline rename starts), name it, move a
        // file into it by drag and drop.
        tool_event(EXPLORER_TOOL, "explorer", "new_folder".into(), Value::Null);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(root.join("New Folder").is_dir());
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let text = serde_json::to_string(state.active[EXPLORER_TOOL].tree.as_deref().unwrap())
                .unwrap();
            assert!(text.contains(r#""renaming":"New Folder""#), "{text}");
            assert!(fills(state.active[EXPLORER_TOOL].tree.as_deref().unwrap()));
        }
        let (action, value) = AssetsAction::Rename {
            id: "New Folder".into(),
            name: "Docs".into(),
        }
        .to_event("files");
        tool_event(EXPLORER_TOOL, "explorer", action, value);
        assert!(panels.apply(engine));
        panels.refresh(engine);
        let (action, value) = AssetsAction::Select(Some("notes.txt".into())).to_event("files");
        tool_event(EXPLORER_TOOL, "explorer", action, value);
        let (action, value) = AssetsAction::Move {
            id: "notes.txt".into(),
            to: "Docs".into(),
        }
        .to_event("files");
        tool_event(EXPLORER_TOOL, "explorer", action, value);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(root.join("Docs/notes.txt").is_file());
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert_eq!(
            session.selected_file().unwrap().relative_path,
            std::path::PathBuf::from("Docs/notes.txt")
        );
        // Deleting goes through the editor's confirmation.
        let (action, value) = AssetsAction::Delete("Docs/notes.txt".into()).to_event("files");
        tool_event(EXPLORER_TOOL, "explorer", action, value);
        assert!(panels.apply(engine));
        assert_eq!(
            engine
                .services_mut()
                .get_mut::<ProjectSession>()
                .unwrap()
                .take_file_delete_request()
                .as_deref(),
            Some("Docs/notes.txt")
        );
        // The explorer tab draws its split view.
        panels.refresh(engine);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, explorer_tab);
        });

        // Collider and script sections on the wheel.
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(wheel))
            .unwrap();
        panels.refresh(engine);
        for role in [BOX_COLLIDER_TOOL, SCRIPT_TOOL, MATERIAL_TOOL] {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[role];
            assert_eq!(active.subject, Some(wheel), "{role}");
            assert!(active.tree.is_ok(), "{role}: {:?}", active.tree);
        }
        // Add Component in the Inspector: a box collider and a new script.
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            format!("add/{wheel}/box"),
            Value::Null,
        );
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            format!("add/{wheel}/script"),
            Value::Null,
        );
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            format!("translation/{wheel}"),
            json!({"axis": 0, "value": 1.5}),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        {
            let session = engine.services().get::<ProjectSession>().unwrap();
            assert!(session.project().collider(wheel).is_some());
            assert!(session.project().scripts.contains_key(&wheel));
            let node = session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == wheel)
                .unwrap();
            assert_eq!(node.transform.translation[0], 1.5);
        }
        // The Inspector tab places the component sections in its slot.
        panels.refresh(engine);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, inspector_tab);
        });
        {
            let state = tools();
            let state = state.borrow();
            let inspector =
                serde_json::to_string(state.active[INSPECTOR_TOOL].tree.as_deref().unwrap())
                    .unwrap();
            assert!(inspector.contains(COMPONENTS_SLOT));
            for role in [BOX_COLLIDER_TOOL, SCRIPT_TOOL] {
                let tree =
                    serde_json::to_value(state.active[role].tree.as_deref().unwrap()).unwrap();
                assert_eq!(tree["type"], "component", "{role}");
            }
        }
        tool_event(
            BOX_COLLIDER_TOOL,
            "section",
            format!("size/{wheel}/0"),
            json!(3.0),
        );
        panels.refresh(engine);
        let save = {
            let state = tools();
            let state = state.borrow();
            let Ok(tree) = state.active[SCRIPT_TOOL].tree.as_deref() else {
                panic!("script tree")
            };
            let text = serde_json::to_string(tree).unwrap();
            let start = text.find("save/").expect("save action");
            text[start..start + text[start..].find('"').unwrap()].to_owned()
        };
        let session = engine.services().get::<ProjectSession>().unwrap();
        let script = session.project().scripts_of(wheel)[0].path.clone();
        let original = axiom_project::Project::read_script(&root, &script).unwrap();
        let edited = original.replace("45.0", "90.0");
        assert_ne!(edited, original);
        tool_event(SCRIPT_TOOL, "section", save, json!(edited));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert_eq!(
            session.project().collider(wheel).unwrap().half_extents[0],
            1.5
        );
        assert_eq!(
            axiom_project::Project::read_script(&root, &script).unwrap(),
            edited
        );

        // Console: script errors with their location; the plugin filters
        // and clears through project_session commands.
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .log(
                crate::shell::LogLevel::Error,
                "script",
                "Scripts/a.rhai (node 1): boom (line 7)",
                Some("Scripts/a.rhai".into()),
                Some(7),
            );
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let text =
                serde_json::to_string(state.active[CONSOLE_TOOL].tree.as_deref().unwrap()).unwrap();
            assert!(text.contains("boom (line 7)"), "{text}");
            assert!(text.contains("Scripts/a.rhai:7"), "{text}");
        }
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, console_tab);
        });
        tool_event(CONSOLE_TOOL, "console", "clear_on_play".into(), Value::Null);
        tool_event(CONSOLE_TOOL, "console", "clear".into(), Value::Null);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert_eq!(session.console().count(), 0);
        assert!(!session.clear_on_play());

        // Edit tools: menu entries with shortcuts; Duplicate copies the car
        // with its wheel; Copy puts the clip on the clipboard and Ctrl+V
        // pastes it back.
        assert!(plugin_menu_entries("Правка")
            .iter()
            .any(|(namespace, entry)| namespace == "edit_tools"
                && entry.action == "duplicate"
                && entry.shortcut.as_deref() == Some("Ctrl+D")));
        // Edit tools (5) and «Создать префаб».
        assert_eq!(plugin_context_entries().len(), 6);
        let count = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .scene
                .nodes
                .len()
        };
        let before = count(engine);
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(car))
            .unwrap();
        run_menu_action("edit_tools", "duplicate");
        run_menu_action("edit_tools", "copy");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert_eq!(count(engine), before + 2);
        let clipboard = tools().borrow_mut().clipboard_out.take().expect("clip");
        assert!(clipboard.contains("axiom_objects"));
        queue_menu_action("edit_tools", "paste", Some(clipboard));
        run_menu_action("edit_tools", "select_all");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert_eq!(count(engine), before + 4);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert_eq!(session.selection().len(), before + 4);

        // Lighting: an extension panel opened as a tab gets its context
        // and edits the project lighting.
        let lighting = panel_tab_id(&PanelKey {
            namespace: "lighting_basic".into(),
            id: "lighting".into(),
        });
        panels.set_open_tabs([lighting]);
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let text =
                serde_json::to_string(state.panel_trees[&lighting].as_deref().unwrap()).unwrap();
            assert!(text.contains("Солнце по умолчанию"), "{text}");
        }
        tools().borrow_mut().events.push((
            PanelKey {
                namespace: "lighting_basic".into(),
                id: "lighting".into(),
            },
            "sun_intensity".into(),
            json!(6.0),
        ));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        assert_eq!(session.project().visual.lighting.directional.intensity, 6.0);
        session.undo().unwrap();
        assert_eq!(session.project().visual.lighting.directional.intensity, 3.0);

        // Lights are objects: the Lighting window adds a Directional Light,
        // its Inspector section edits it, and the scene uses it.
        tools().borrow_mut().events.push((
            PanelKey {
                namespace: "lighting_basic".into(),
                id: "lighting".into(),
            },
            "add/directional".into(),
            Value::Null,
        ));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let sun = engine
            .services()
            .get::<ProjectSession>()
            .unwrap()
            .selected()
            .unwrap();
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[LIGHT_TOOL];
            assert_eq!(active.subject, Some(sun));
            let text = serde_json::to_string(active.tree.as_deref().unwrap()).unwrap();
            assert!(text.contains(&format!("shadows/{sun}")), "{text}");
            let window =
                serde_json::to_string(state.panel_trees[&lighting].as_deref().unwrap()).unwrap();
            assert!(window.contains(&format!("select/{sun}")), "{window}");
            assert!(!window.contains("Солнце по умолчанию"), "{window}");
        }
        tool_event(
            LIGHT_TOOL,
            "section",
            format!("intensity/{sun}"),
            json!(5.0),
        );
        tool_event(LIGHT_TOOL, "section", format!("kind/{sun}"), json!("Spot"));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        let light = session.project().lights.components[&sun];
        assert_eq!(light.kind, axiom_project::LightKind::Spot);
        let lights = session.project().resolved_lights().unwrap();
        assert_eq!(lights.rig.directional.intensity, 0.0);
        assert_eq!(lights.rig.local.len(), 1);

        // Audio: a sound file dropped on an object in the Hierarchy adds an
        // Audio Source; its Inspector section edits it.
        std::fs::create_dir_all(root.join("Audio")).unwrap();
        std::fs::copy(
            repo.join("testdata/orb-run/Audio/chime.ogg"),
            root.join("Audio/chime.ogg"),
        )
        .unwrap();
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .files_changed();
        let (action, value) = TreeAction::Drop {
            id: Some(car.to_string()),
            source: "asset".into(),
            item: "Audio/chime.ogg".into(),
        }
        .to_event("nodes");
        tool_event(HIERARCHY_TOOL, "hierarchy", action, value);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(car))
            .unwrap();
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[AUDIO_TOOL];
            assert_eq!(active.subject, Some(car));
            let text = serde_json::to_string(active.tree.as_deref().unwrap()).unwrap();
            assert!(
                text.contains("Audio/chime.ogg") && text.contains(&format!("volume/{car}")),
                "{text}"
            );
        }
        tool_event(AUDIO_TOOL, "section", format!("volume/{car}"), json!(0.25));
        tool_event(AUDIO_TOOL, "section", format!("loop/{car}"), json!(true));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        let source = &session.project().audio.components[&car];
        assert_eq!(source.clip.as_deref(), Some("Audio/chime.ogg"));
        assert_eq!((source.volume, source.looping), (0.25, true));

        // Add Object window: drawn by object_catalog only while open; a
        // tile click creates under the target and closes the window.
        panels.refresh(engine);
        assert!(!tools().borrow().active.contains_key(CATALOG_TOOL));
        {
            let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
            session.request_add_object(Some(car));
            let request = session.take_add_request().unwrap();
            session.set_catalog_target(Some(request));
        }
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            assert_eq!(state.providers[CATALOG_TOOL], "object_catalog");
            let text =
                serde_json::to_string(state.active[CATALOG_TOOL].tree.as_deref().unwrap()).unwrap();
            assert!(
                text.contains("particle_system") && text.contains("внутрь"),
                "{text}"
            );
        }
        let before = engine
            .services()
            .get::<ProjectSession>()
            .unwrap()
            .project()
            .scene
            .nodes
            .len();
        let (action, value) =
            axiom_plugin_sdk::ui::AssetsAction::Select(Some("point_light".into()))
                .to_event("items");
        tool_event(CATALOG_TOOL, "catalog", action, value);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        {
            let session = engine.services().get::<ProjectSession>().unwrap();
            let project = session.project();
            assert_eq!(project.scene.nodes.len(), before + 1);
            let light = session.selected().unwrap();
            assert!(project.lights.components.contains_key(&light));
            let node = project
                .scene
                .nodes
                .iter()
                .find(|node| node.id == light)
                .unwrap();
            assert_eq!(node.parent, Some(car));
            assert!(session.catalog_target().is_none(), "the window closes");
        }
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .undo()
            .unwrap();
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(car))
            .unwrap();

        // Particle System: added from the Inspector, a preset and a field
        // edited in its own section (one undo step each).
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            format!("add/{car}/particles"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            assert_eq!(state.providers[PARTICLES_TOOL], "particles_basic");
            let text = serde_json::to_string(state.active[PARTICLES_TOOL].tree.as_deref().unwrap())
                .unwrap();
            assert!(text.contains(&format!("preset/{car}")), "{text}");
        }
        tool_event(
            PARTICLES_TOOL,
            "section",
            format!("preset/{car}"),
            json!("Искры"),
        );
        tool_event(
            PARTICLES_TOOL,
            "section",
            format!("speed/{car}"),
            json!(7.5),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        {
            let session = engine.services().get::<ProjectSession>().unwrap();
            let particles = &session.project().particles.components[&car];
            assert_eq!(particles.blend, axiom_game::effects::Blend::Additive);
            assert_eq!(particles.speed, 7.5);
            assert!(
                session.particle_restarts() > 0,
                "a preset restarts the preview"
            );
        }
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .undo()
            .unwrap();
        assert_eq!(
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .particles
                .components[&car]
                .speed,
            6.0,
            "undo reverts only the last edit"
        );

        // Prefabs: «Создать префаб» on the selected car writes the file;
        // the Inspector section shows the instance.
        run_menu_action("prefab_section", "create");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let path = engine
            .services()
            .get::<ProjectSession>()
            .unwrap()
            .project()
            .prefabs
            .get(&car)
            .cloned()
            .expect("car is an instance");
        assert!(root.join(&path).is_file());
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let text =
                serde_json::to_string(state.active[PREFAB_TOOL].tree.as_deref().unwrap()).unwrap();
            assert!(text.contains(&format!("unpack/{car}")), "{text}");
        }
        tool_event(PREFAB_TOOL, "section", format!("unpack/{car}"), Value::Null);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(engine
            .services()
            .get::<ProjectSession>()
            .unwrap()
            .project()
            .prefabs
            .is_empty());

        // Rigidbody: added from the Inspector, edited in its own section;
        // the collider section edits the trigger flag.
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            format!("add/{car}/rigidbody"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            assert_eq!(state.providers[RIGIDBODY_TOOL], "rigidbody_basic");
            let text = serde_json::to_string(state.active[RIGIDBODY_TOOL].tree.as_deref().unwrap())
                .unwrap();
            assert!(text.contains(&format!("mass/{car}")), "{text}");
        }
        tool_event(RIGIDBODY_TOOL, "section", format!("mass/{car}"), json!(3.0));
        tool_event(
            RIGIDBODY_TOOL,
            "section",
            format!("gravity_scale/{car}"),
            json!(0.5),
        );
        tool_event(
            BOX_COLLIDER_TOOL,
            "section",
            format!("trigger/{car}"),
            json!(true),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        {
            let session = engine.services().get::<ProjectSession>().unwrap();
            let spec = session.project().collider(car).unwrap();
            assert!(spec.dynamic);
            assert_eq!(
                (
                    spec.physics.mass,
                    spec.physics.gravity_scale,
                    spec.physics.trigger
                ),
                (3.0, 0.5, true)
            );
        }
        tool_event(
            RIGIDBODY_TOOL,
            "section",
            format!("remove/{car}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert!(!session.project().collider(car).unwrap().dynamic);

        // Player Input: a window (not listed in «Окно») opened from
        // «Файл»; its edits are written to ProjectSettings.json and drive
        // the game's input.
        let key = PanelKey {
            namespace: "player_input".into(),
            id: "input".into(),
        };
        let settings_tab = panel_tab_id(&key);
        assert!(is_window_panel(settings_tab));
        assert!(plugin_panels().iter().all(|(id, _)| *id != settings_tab));
        let entries = plugin_menu_entries("Файл");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].1.label, "Настройки ввода");
        activate(&entries[0].0, &entries[0].1, None);
        assert_eq!(take_window_requests(), [settings_tab]);
        panels.set_open_tabs([settings_tab]);
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let text = serde_json::to_string(state.panel_trees[&settings_tab].as_deref().unwrap())
                .unwrap();
            assert!(text.contains("add_key/2/positive"), "{text}");
        }
        tools()
            .borrow_mut()
            .events
            .push((key.clone(), "add_key/2/positive".into(), json!("E")));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        let settings = session.project_settings().unwrap();
        assert_eq!(settings.input[2].positive, ["Space", "PadSouth", "E"]);
        assert!(root.join(axiom_project::SETTINGS_FILE).is_file());
        let input = settings.compile_input().unwrap();
        session
            .project()
            .start_project_game(session.root(), &input)
            .unwrap()
            .shutdown()
            .unwrap();

        // Several objects: the Inspector edits their transforms together,
        // shows only shared components and each edit undoes as one step.
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session
            .select_with(&[car, wheel], crate::shell::SelectMode::Replace)
            .unwrap();
        // The car has a sound: only the wheel gets one.
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            "m_add/audio".into(),
            Value::Null,
        );
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            "m_translation".into(),
            json!({"axis": 1, "value": 7.0}),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let text = serde_json::to_string(state.active[INSPECTOR_TOOL].tree.as_deref().unwrap())
                .unwrap();
            assert!(text.contains("2 объекта"), "{text}");
            assert!(state.active.contains_key(BOX_COLLIDER_TOOL));
            assert!(
                state.active.contains_key(AUDIO_TOOL),
                "both have a sound now"
            );
            assert!(!state.active.contains_key(PREFAB_TOOL));
        }
        tool_event(
            BOX_COLLIDER_TOOL,
            "section",
            format!("trigger/{wheel}"),
            json!(true),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        for id in [car, wheel] {
            assert!(session.project().collider(id).unwrap().physics.trigger);
            let node = session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id);
            assert_eq!(node.unwrap().transform.translation[1], 7.0);
        }
        session.undo().unwrap();
        // The car was a trigger before (Rigidbody step above).
        assert!(!session.project().collider(wheel).unwrap().physics.trigger);
        assert!(session.project().collider(car).unwrap().physics.trigger);
        session.undo().unwrap();
        assert!(session
            .project()
            .scene
            .nodes
            .iter()
            .filter(|node| [car, wheel].contains(&node.id))
            .all(|node| node.transform.translation[1] != 7.0));

        // Materials as files: created for the car from the Inspector, then
        // edited in the asset inspector when the file is selected.
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let car = session
            .add_object(
                request,
                ObjectType::Mesh(axiom_assets::builtin::Primitive::Cube),
            )
            .unwrap();
        session.select(Some(car)).unwrap();
        tool_event(
            INSPECTOR_TOOL,
            "inspector",
            format!("add/{car}/material"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let path = session.project().surfaces.assignments[&car].clone();
        assert!(
            path.starts_with("Materials/") && path.ends_with(".amat"),
            "{path}"
        );
        session.select_file(std::path::Path::new(&path)).unwrap();
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            assert_eq!(state.providers[ASSET_TOOL], "asset_inspector");
            let text =
                serde_json::to_string(state.active[ASSET_TOOL].tree.as_deref().unwrap()).unwrap();
            assert!(text.contains("(Material)"), "{text}");
        }
        tool_event(ASSET_TOOL, "section", "metallic".into(), json!(0.75));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert_eq!(
            session
                .project()
                .surfaces
                .for_node(car)
                .unwrap()
                .pbr
                .metallic,
            0.75
        );
        let saved = axiom_assets::surfaces::MaterialFile::load(&root, &path).unwrap();
        assert_eq!(saved.pbr.metallic, 0.75);

        // glTF: the asset inspector imports a model; dropping it on the
        // Hierarchy places its prefab.
        std::fs::create_dir_all(root.join("Models")).unwrap();
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf/demo.gltf"),
            root.join("Models/demo.gltf"),
        )
        .unwrap();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session.files_changed();
        session
            .select_file(std::path::Path::new("Models/demo.gltf"))
            .unwrap();
        panels.refresh(engine);
        {
            let state = tools();
            let state = state.borrow();
            let text =
                serde_json::to_string(state.active[ASSET_TOOL].tree.as_deref().unwrap()).unwrap();
            assert!(text.contains(r#""action":"import""#), "{text}");
        }
        tool_event(ASSET_TOOL, "section", "import".into(), Value::Null);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(root.join("Models/demo.aprefab").is_file());
        let nodes = engine
            .services()
            .get::<ProjectSession>()
            .unwrap()
            .project()
            .scene
            .nodes
            .len();
        tool_event(
            HIERARCHY_TOOL,
            "hierarchy",
            "nodes:drop".into(),
            json!({"id": null, "item": "Models/demo.gltf", "source": "assets"}),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert_eq!(
            session.project().scene.nodes.len(),
            nodes + 5,
            "a root and 4 nodes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Render `draw` offscreen (wgpu GL/software) and save a PNG.
    fn screenshot(path: &std::path::Path, size: [u32; 2], mut draw: impl FnMut(&egui::Context)) {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .expect("no adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let ctx = egui::Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let mut output = None;
        for _ in 0..12 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0] as f32, size[1] as f32),
                )),
                ..Default::default()
            };
            output = Some(ctx.run(input, &mut draw));
            for (id, delta) in &output.as_ref().unwrap().textures_delta.set {
                renderer.update_texture(&device, &queue, *id, delta);
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        let output = output.unwrap();
        let jobs = ctx.tessellate(output.shapes, 1.0);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: 1.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = renderer.update_buffers(&device, &queue, &mut encoder, &jobs, &screen);
        queue.submit(extra);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            renderer.render(&mut pass.forget_lifetime(), &jobs, &screen);
        }
        let row = (size[0] * 4).div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * size[1]) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::Maintain::Wait);
        let data = buffer.slice(..).get_mapped_range();
        let mut pixels = Vec::with_capacity((size[0] * size[1] * 4) as usize);
        for y in 0..size[1] {
            let start = (y * row) as usize;
            pixels.extend_from_slice(&data[start..start + (size[0] * 4) as usize]);
        }
        image::RgbaImage::from_raw(size[0], size[1], pixels)
            .unwrap()
            .save(path)
            .unwrap();
    }

    /// Screenshots of the WASM tools for review: AXIOM_TEST_PLUGINS (built
    /// plugins) and AXIOM_SCREENSHOTS (output folder).
    #[test]
    #[ignore]
    fn screenshot_tools() {
        let source = std::path::PathBuf::from(std::env::var_os("AXIOM_TEST_PLUGINS").unwrap());
        let out = std::path::PathBuf::from(std::env::var_os("AXIOM_SCREENSHOTS").unwrap());
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-shots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let copy = |from: &std::path::Path, to: &std::path::Path| {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_file() {
                    std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
                }
            }
        };
        copy(&repo.join("contracts"), &root.join("contracts"));
        copy(
            &repo.join("testdata/orb-run/Scripts"),
            &root.join("Scripts"),
        );
        copy(&repo.join("testdata/orb-run/Scenes"), &root.join("Scenes"));
        copy(&repo.join("testdata/models"), &root.join("Models"));
        copy(&repo.join("testdata/textures"), &root.join("Textures"));
        copy(&repo.join("testdata/shaders"), &root.join("Shaders"));
        std::fs::create_dir_all(root.join("Audio")).unwrap();
        std::fs::write(root.join("Audio/click.wav"), [0u8; 64]).unwrap();
        let mut sky = image::RgbaImage::new(64, 64);
        for (x, y, pixel) in sky.enumerate_pixels_mut() {
            *pixel = image::Rgba([40 + x as u8 * 2, 90 + y as u8, 200, 255]);
        }
        sky.save(root.join("Textures/sky.png")).unwrap();
        std::fs::write(root.join("readme.txt"), "Project notes").unwrap();
        for id in ["hierarchy_tree", "inspector_basic", "project_browser"] {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        {
            let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
            let car = session.add_cube().unwrap();
            let wheel = session.add_cube().unwrap();
            session
                .reparent_object(
                    wheel,
                    Some(car),
                    session.document_generation(),
                    session.revision(),
                )
                .unwrap();
            session.request_add_object(None);
            let request = session.take_add_request().unwrap();
            session
                .add_object(request, crate::object_catalog::ObjectType::Camera)
                .unwrap();
        }
        let mut panels = WasmPanels::default();
        let mut event = |engine: &mut Engine, action: AssetsAction| {
            let (name, value) = action.to_event("files");
            tool_event(EXPLORER_TOOL, "explorer", name, value);
            panels.apply(engine);
            panels.refresh(engine);
        };
        panels_refresh(engine);
        event(engine, AssetsAction::Open("Textures".into()));
        event(
            engine,
            AssetsAction::Select(Some("Textures/sky.png".into())),
        );
        let shot = |name: &str, size: [u32; 2], tab: fn(&mut egui::Ui)| {
            screenshot(&out.join(name), size, |ctx| {
                egui::CentralPanel::default().show(ctx, tab);
            });
        };
        shot("explorer-grid.png", [1100, 380], explorer_tab);
        shot("inspector-image.png", [360, 420], inspector_tab);
        shot("hierarchy.png", [300, 200], hierarchy_tab);
        tool_event(EXPLORER_TOOL, "explorer", "up".into(), Value::Null);
        tool_event(EXPLORER_TOOL, "explorer", "list".into(), Value::Null);
        event(engine, AssetsAction::Open("Scripts".into()));
        event(
            engine,
            AssetsAction::Select(Some("Scripts/orb-player.rhai".into())),
        );
        shot("explorer-list.png", [1100, 300], explorer_tab);
        shot("inspector-script.png", [420, 460], inspector_tab);
        tool_event(EXPLORER_TOOL, "explorer", "grid".into(), Value::Null);
        tool_event(EXPLORER_TOOL, "explorer", "search".into(), json!("e"));
        event(engine, AssetsAction::Select(None));
        shot("explorer-search.png", [1100, 420], explorer_tab);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore]
    fn screenshot_glyphs() {
        let out = std::path::PathBuf::from(std::env::var_os("AXIOM_SCREENSHOTS").unwrap());
        let glyphs =
            std::env::var("AXIOM_GLYPHS").unwrap_or_else(|_| "◀ ▶ ⏴ ⏵ ⏶ ➕ ⊞ ☰ ⟳ 🔍".into());
        screenshot(&out.join("glyphs.png"), [900, 60], |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for glyph in glyphs.split(' ') {
                        let _ = ui.button(glyph);
                    }
                });
            });
        });
    }

    fn panels_refresh(engine: &Engine) {
        WasmPanels::default().refresh(engine);
    }

    /// The Effects category with real modules: Add Component lists the six
    /// effect plugins, their sections edit the components (every Visual
    /// Effect preset passes the engine's validation) and remove them.
    #[test]
    fn wasm_tools_add_edit_and_remove_effect_components() {
        use axiom_project::EffectKind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-effects-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let plugins = [
            "halo_basic",
            "lens_flare_basic",
            "line_renderer",
            "trail_renderer",
            "projector_basic",
            "visual_effect",
        ];
        for id in plugins {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let id = session.add_cube().unwrap();
        session.select(Some(id)).unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        // Add Component › Эффекты: one entry per plugin.
        let entries: Vec<_> = component_entries()
            .into_iter()
            .filter(|(_, _, group)| group == "Эффекты")
            .collect();
        let mut titles: Vec<&str> = entries
            .iter()
            .map(|(_, entry, _)| entry.label.as_str())
            .collect();
        titles.sort();
        assert_eq!(
            titles,
            [
                "Halo",
                "Lens Flare",
                "Line Renderer",
                "Projector",
                "Trail Renderer",
                "Visual Effect"
            ]
        );
        for (namespace, entry, _) in &entries {
            run_component_entry(namespace, entry);
        }
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let effects = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .effects
                .clone()
        };
        assert_eq!(effects(engine).kinds(id).len(), 6);
        panels.refresh(engine);
        for role in [
            HALO_TOOL,
            LENS_FLARE_TOOL,
            LINE_TOOL,
            TRAIL_TOOL,
            PROJECTOR_TOOL,
            VISUAL_EFFECT_TOOL,
        ] {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[role];
            assert_eq!(active.subject, Some(id), "{role}");
            let text = serde_json::to_string(active.tree.as_deref().unwrap()).unwrap();
            assert!(text.contains(&format!("remove/{id}")), "{role}: {text}");
        }
        tool_event(HALO_TOOL, "section", format!("size/{id}"), json!(3.0));
        tool_event(
            LENS_FLARE_TOOL,
            "section",
            format!("directional/{id}"),
            json!(true),
        );
        tool_event(LINE_TOOL, "section", format!("point_add/{id}"), Value::Null);
        tool_event(TRAIL_TOOL, "section", format!("time/{id}"), json!(2.0));
        tool_event(
            PROJECTOR_TOOL,
            "section",
            format!("projection/{id}"),
            json!("Параллельная"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = effects(engine);
        assert_eq!(current.halos[&id].size, 3.0);
        assert!(current.lens_flares[&id].directional);
        assert_eq!(current.lines[&id].points.len(), 3);
        assert_eq!(current.trails[&id].time, 2.0);
        assert!(current.projectors[&id].orthographic);
        // Every preset is valid for the engine (else set_effect fails).
        for preset in [
            "Светлячки",
            "Галактика",
            "Фонтан",
            "Снегопад",
            "Магическая сфера",
            "Искры",
        ] {
            tool_event(
                VISUAL_EFFECT_TOOL,
                "section",
                format!("preset/{id}"),
                json!(preset),
            );
            assert!(panels.apply(engine));
            assert_eq!(panels.status, None, "{preset}");
        }
        assert_eq!(
            effects(engine).visual_effects[&id].burst,
            3000,
            "the last preset"
        );
        tool_event(HALO_TOOL, "section", format!("remove/{id}"), Value::Null);
        assert!(panels.apply(engine));
        assert!(!effects(engine).has(id, EffectKind::Halo));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The Events category with real modules: Add Component lists the five
    /// event plugins, they follow Unity's rules (one Event System, a
    /// camera for the Physics Raycaster) and their sections edit them.
    #[test]
    fn wasm_tools_add_edit_and_remove_event_components() {
        use crate::object_catalog::ObjectType;
        use axiom_project::EventComponentKind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-events-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        for id in [
            "event_system",
            "standalone_input_module",
            "physics_raycaster",
            "graphic_raycaster",
            "event_trigger",
        ] {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let button = session.add_cube().unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let camera = session.add_object(request, ObjectType::Camera).unwrap();
        session.select(Some(button)).unwrap();
        let name = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.id == button)
            .unwrap()
            .name
            .clone();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries: Vec<_> = component_entries()
            .into_iter()
            .filter(|(_, _, group)| group == "События")
            .collect();
        let entry = |title: &str| {
            entries
                .iter()
                .find(|(_, entry, _)| entry.label == title)
                .unwrap_or_else(|| panic!("{title}"))
                .clone()
        };
        assert_eq!(entries.len(), 5);
        // A Physics Raycaster needs a camera, and brings it.
        let (namespace, raycaster, _) = entry("Physics Raycaster");
        run_component_entry(&namespace, &raycaster);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        assert!(!session.project().cameras.is_empty());
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        assert!(session.undo().unwrap());
        for title in [
            "Standalone Input Module",
            "Graphic Raycaster",
            "Event Trigger",
        ] {
            let (namespace, item, _) = entry(title);
            run_component_entry(&namespace, &item);
            assert!(panels.apply(engine));
            assert_eq!(panels.status, None, "{title}");
        }
        let events = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .events
                .clone()
        };
        // The input module brought the Event System along.
        assert_eq!(events(engine).kinds(button).len(), 5 - 1);
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(camera))
            .unwrap();
        run_component_entry(&namespace, &raycaster);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(events(engine).has(camera, EventComponentKind::PhysicsRaycaster));
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(button))
            .unwrap();
        panels.refresh(engine);
        for role in [
            EVENT_SYSTEM_TOOL,
            INPUT_MODULE_TOOL,
            GRAPHIC_RAYCASTER_TOOL,
            EVENT_TRIGGER_TOOL,
        ] {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[role];
            assert_eq!(active.subject, Some(button), "{role}");
            assert!(active.tree.is_ok(), "{role}: {:?}", active.tree);
        }
        tool_event(
            EVENT_TRIGGER_TOOL,
            "section",
            format!("entry_add/{button}"),
            json!("PointerClick"),
        );
        tool_event(
            EVENT_SYSTEM_TOOL,
            "section",
            format!("first_selected/{button}"),
            json!(format!("{name} #{button}")),
        );
        tool_event(
            INPUT_MODULE_TOOL,
            "section",
            format!("cancel/{button}"),
            json!("jump"),
        );
        tool_event(
            GRAPHIC_RAYCASTER_TOOL,
            "section",
            format!("blocking/{button}"),
            json!("Коллайдеры"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = events(engine);
        assert_eq!(
            current.triggers[&button].entries[0].argument,
            "on_pointer_click"
        );
        assert_eq!(current.event_systems[&button].first_selected, Some(button));
        assert_eq!(current.input_modules[&button].cancel, "jump");
        assert_eq!(
            current.graphic_raycasters[&button].blocking,
            axiom_game::events::Blocking::ThreeD
        );
        tool_event(
            EVENT_TRIGGER_TOOL,
            "section",
            format!("remove/{button}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(!events(engine).has(button, EventComponentKind::Trigger));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The Input category with real modules: Player Input objects and the
    /// Player Input Manager are added, limited and edited.
    #[test]
    fn wasm_tools_add_edit_and_remove_input_components() {
        use axiom_project::PlayerComponentKind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-input-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        for id in ["player_input_component", "player_input_manager"] {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let first = session.add_cube().unwrap();
        let second = session.add_cube().unwrap();
        session.select(Some(first)).unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries: Vec<_> = component_entries()
            .into_iter()
            .filter(|(_, _, group)| group == "Ввод")
            .collect();
        let entry = |title: &str| {
            entries
                .iter()
                .find(|(_, entry, _)| entry.label == title)
                .unwrap_or_else(|| panic!("{title}"))
                .clone()
        };
        assert_eq!(entries.len(), 2);
        let (namespace, player, _) = entry("Player Input");
        let (manager_namespace, manager, _) = entry("Player Input Manager");
        run_component_entry(&namespace, &player);
        run_component_entry(&manager_namespace, &manager);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(second))
            .unwrap();
        run_component_entry(&namespace, &player);
        assert!(panels.apply(engine));
        // A second manager is refused.
        run_component_entry(&manager_namespace, &manager);
        panels.apply(engine);
        assert!(panels.status.is_some(), "one manager per scene");
        panels.status = None;
        let players = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .players
                .clone()
        };
        assert_eq!(players(engine).players.len(), 2);
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(first))
            .unwrap();
        panels.refresh(engine);
        for role in [PLAYER_INPUT_TOOL, PLAYER_MANAGER_TOOL] {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[role];
            assert_eq!(active.subject, Some(first), "{role}");
            assert!(active.tree.is_ok(), "{role}: {:?}", active.tree);
        }
        tool_event(
            PLAYER_INPUT_TOOL,
            "section",
            format!("scheme/{first}"),
            json!("Геймпад"),
        );
        tool_event(
            PLAYER_MANAGER_TOOL,
            "section",
            format!("join_behavior/{first}"),
            json!("Действие входа"),
        );
        tool_event(
            PLAYER_MANAGER_TOOL,
            "section",
            format!("max_players/{first}"),
            json!(2),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = players(engine);
        assert_eq!(
            current.players[&first].scheme,
            axiom_project::PlayerScheme::Gamepad
        );
        let manager = &current.managers[&first];
        assert_eq!(
            (manager.join_behavior, manager.max_players),
            (axiom_project::JoinBehavior::JoinAction, 2)
        );
        tool_event(
            PLAYER_INPUT_TOOL,
            "section",
            format!("remove/{first}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(!players(engine).has(first, PlayerComponentKind::PlayerInput));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_tools_add_edit_and_remove_layout_components() {
        use crate::object_catalog::{AddRequest, ObjectType};
        use axiom_project::UiComponentKind as Kind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-layout-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let ids = [
            "rect_transform",
            "canvas_basic",
            "canvas_scaler",
            "canvas_group",
            "horizontal_layout_group",
            "vertical_layout_group",
            "grid_layout_group",
            "layout_element",
            "content_size_fitter",
            "aspect_ratio_fitter",
        ];
        for id in ids {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let request = |session: &ProjectSession, parent| AddRequest {
            parent,
            generation: session.document_generation(),
        };
        let canvas = session
            .add_object(request(session, None), ObjectType::Canvas)
            .unwrap();
        let button = session
            .add_object(request(session, Some(canvas)), ObjectType::Empty)
            .unwrap();
        session.select(Some(canvas)).unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries: Vec<_> = component_entries()
            .into_iter()
            .filter(|(_, _, group)| group == "Макет")
            .collect();
        assert_eq!(entries.len(), 10);
        let entry = |title: &str| {
            entries
                .iter()
                .find(|(_, entry, _)| entry.label == title)
                .unwrap_or_else(|| panic!("{title}"))
                .clone()
        };
        let (namespace, group, _) = entry("Horizontal Layout Group");
        run_component_entry(&namespace, &group);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        // A second layout group on the same object is refused.
        let (namespace, grid, _) = entry("Grid Layout Group");
        run_component_entry(&namespace, &grid);
        panels.apply(engine);
        assert!(panels.status.is_some(), "one layout group per object");
        panels.status = None;
        let select = |engine: &mut axiom_core::Engine, id| {
            engine
                .services_mut()
                .get_mut::<ProjectSession>()
                .unwrap()
                .select(Some(id))
                .unwrap();
        };
        select(engine, button);
        let (namespace, element, _) = entry("Layout Element");
        run_component_entry(&namespace, &element);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let ui = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .ui
                .clone()
        };
        assert!(ui(engine).has(canvas, Kind::HorizontalLayoutGroup));
        assert!(ui(engine).has(button, Kind::LayoutElement));
        // The button's sections, driven by the canvas's group.
        panels.refresh(engine);
        for role in [RECT_TRANSFORM_TOOL, LAYOUT_ELEMENT_TOOL] {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[role];
            assert_eq!(active.subject, Some(button), "{role}");
            let tree = active.tree.as_deref().expect(role);
            let text = serde_json::to_string(tree).unwrap();
            if role == RECT_TRANSFORM_TOOL {
                assert!(text.contains("Horizontal Layout Group"), "{text}");
            }
        }
        tool_event(
            LAYOUT_ELEMENT_TOOL,
            "section",
            format!("preferred_width.on/{button}"),
            json!(true),
        );
        tool_event(
            RECT_TRANSFORM_TOOL,
            "section",
            format!("preset/{button}"),
            json!("Растянуть"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = ui(engine);
        assert_eq!(current.layout_elements[&button].preferred_width, Some(0.0));
        assert_eq!(current.rect_transforms[&button].anchor_max, [1.0, 1.0]);
        // The canvas's sections.
        select(engine, canvas);
        panels.refresh(engine);
        for role in [
            CANVAS_TOOL,
            CANVAS_SCALER_TOOL,
            RECT_TRANSFORM_TOOL,
            HORIZONTAL_GROUP_TOOL,
        ] {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[role];
            assert_eq!(active.subject, Some(canvas), "{role}");
            assert!(active.tree.is_ok(), "{role}: {:?}", active.tree);
        }
        tool_event(
            HORIZONTAL_GROUP_TOOL,
            "section",
            format!("padding/{canvas}"),
            json!({"axis": 0, "value": 16.0}),
        );
        tool_event(
            CANVAS_SCALER_TOOL,
            "section",
            format!("mode/{canvas}"),
            json!("По размеру экрана"),
        );
        tool_event(
            CANVAS_TOOL,
            "section",
            format!("render_mode/{canvas}"),
            json!("В мире"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = ui(engine);
        assert_eq!(current.horizontal_groups[&canvas].padding[0], 16.0);
        assert_eq!(
            current.canvases[&canvas].render_mode,
            axiom_project::RenderMode::WorldSpace
        );
        assert_eq!(
            current.canvas_scalers[&canvas].mode,
            axiom_project::UiScaleMode::ScaleWithScreenSize
        );
        tool_event(
            HORIZONTAL_GROUP_TOOL,
            "section",
            format!("remove/{canvas}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(!ui(engine).has(canvas, Kind::HorizontalLayoutGroup));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_tools_add_edit_and_remove_ui_controls() {
        use crate::object_catalog::{AddRequest, ObjectType};
        use axiom_project::UiComponentKind as Kind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-ui-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let ids = [
            "ui_image",
            "ui_raw_image",
            "ui_text",
            "ui_mask",
            "ui_rect_mask_2d",
            "ui_outline",
            "ui_shadow",
            "ui_position_as_uv1",
            "ui_selectable",
            "ui_button",
            "ui_toggle",
            "ui_toggle_group",
            "ui_slider",
            "ui_scrollbar",
            "ui_scroll_rect",
            "ui_dropdown",
            "ui_input_field",
        ];
        for id in ids {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let request = |session: &ProjectSession, parent| AddRequest {
            parent,
            generation: session.document_generation(),
        };
        let canvas = session
            .add_object(request(session, None), ObjectType::Canvas)
            .unwrap();
        let button = session
            .add_object(request(session, Some(canvas)), ObjectType::Empty)
            .unwrap();
        let label = session
            .add_object(request(session, Some(button)), ObjectType::Empty)
            .unwrap();
        session.select(Some(button)).unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries: Vec<_> = component_entries()
            .into_iter()
            .filter(|(_, _, group)| group == "UI")
            .collect();
        assert_eq!(entries.len(), 17);
        // Each lists the icon its Inspector section shows.
        assert!(entries
            .iter()
            .all(|(_, entry, _)| entry.icon.as_deref().is_some_and(|icon| !icon.is_empty())));
        let image = entries
            .iter()
            .find(|(_, entry, _)| entry.label == "Image")
            .unwrap();
        assert_eq!(image.1.icon.as_deref(), Some("ui_image"));
        let entry = |title: &str| {
            entries
                .iter()
                .find(|(_, entry, _)| entry.label == title)
                .unwrap_or_else(|| panic!("{title}"))
                .clone()
        };
        let add = |panels: &mut WasmPanels, engine: &mut axiom_core::Engine, title: &str| {
            let (namespace, item, _) = entry(title);
            run_component_entry(&namespace, &item);
            panels.apply(engine);
            panels.status.take()
        };
        for title in ["Image", "Button", "Shadow"] {
            assert_eq!(add(&mut panels, engine, title), None, "{title}");
        }
        // One graphic and one control per object.
        assert!(add(&mut panels, engine, "Raw Image").is_some());
        assert!(add(&mut panels, engine, "Slider").is_some());
        let select = |engine: &mut axiom_core::Engine, id| {
            engine
                .services_mut()
                .get_mut::<ProjectSession>()
                .unwrap()
                .select(Some(id))
                .unwrap();
        };
        select(engine, label);
        assert_eq!(add(&mut panels, engine, "Text"), None);
        let ui = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .ui
                .clone()
        };
        assert!(ui(engine).has(button, Kind::Image));
        assert!(ui(engine).has(button, Kind::Button));
        assert!(ui(engine).has(label, Kind::Text));
        select(engine, button);
        panels.refresh(engine);
        for role in [UI_IMAGE_TOOL, UI_BUTTON_TOOL, UI_SHADOW_TOOL] {
            let state = tools();
            let state = state.borrow();
            let active = &state.active[role];
            assert_eq!(active.subject, Some(button), "{role}");
            let text = serde_json::to_string(active.tree.as_deref().expect(role)).unwrap();
            if role == UI_BUTTON_TOOL {
                assert!(text.contains("on_click:add"), "{text}");
            }
        }
        tool_event(
            UI_IMAGE_TOOL,
            "section",
            format!("color/{button}"),
            json!([0.2, 0.4, 0.8, 1.0]),
        );
        tool_event(
            UI_BUTTON_TOOL,
            "section",
            format!("on_click:add/{button}"),
            json!(true),
        );
        tool_event(
            UI_BUTTON_TOOL,
            "section",
            format!("color_pressed/{button}"),
            json!([1.0, 0.0, 0.0, 1.0]),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        tool_event(
            UI_BUTTON_TOOL,
            "section",
            format!("on_click:0:function/{button}"),
            json!("on_play"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = ui(engine);
        assert_eq!(current.images[&button].color, [0.2, 0.4, 0.8, 1.0]);
        let settings = &current.buttons[&button];
        assert_eq!(settings.on_click.len(), 1);
        assert_eq!(settings.on_click[0].function, "on_play");
        assert_eq!(settings.selectable.colors.pressed, [1.0, 0.0, 0.0, 1.0]);
        select(engine, label);
        panels.refresh(engine);
        tool_event(
            UI_TEXT_TOOL,
            "section",
            format!("text/{label}"),
            json!("Играть"),
        );
        assert!(panels.apply(engine));
        assert_eq!(ui(engine).texts[&label].text, "Играть");
        select(engine, button);
        panels.refresh(engine);
        tool_event(
            UI_BUTTON_TOOL,
            "section",
            format!("remove/{button}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(!ui(engine).has(button, Kind::Button));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_tools_add_edit_and_remove_mesh_and_navigation_components() {
        use axiom_project::NavComponentKind as Nav;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-meshnav-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        for id in [
            "mesh_filter",
            "mesh_renderer",
            "skinned_mesh_renderer",
            "nav_mesh_agent",
            "nav_mesh_obstacle",
            "off_mesh_link",
        ] {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let add = |session: &mut ProjectSession| {
            let request = crate::object_catalog::AddRequest {
                parent: None,
                generation: session.document_generation(),
            };
            let kind = crate::object_catalog::ObjectType::parse("cube").unwrap();
            session.add_object(request, kind).unwrap()
        };
        let cube = add(session);
        let other = add(session);
        session.select(Some(cube)).unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries: Vec<_> = component_entries();
        let entry = |group: &str, title: &str| {
            entries
                .iter()
                .find(|(_, entry, found)| entry.label == title && found == group)
                .unwrap_or_else(|| panic!("{group} {title}"))
                .clone()
        };
        let state = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .clone()
        };
        // A cube has a Mesh Filter and a Mesh Renderer.
        for role in [MESH_FILTER_TOOL, MESH_RENDERER_TOOL] {
            let tools = tools();
            let tools = tools.borrow();
            let active = &tools.active[role];
            assert_eq!(active.subject, Some(cube), "{role}");
            assert!(active.tree.is_ok(), "{role}: {:?}", active.tree);
        }
        tool_event(
            MESH_FILTER_TOOL,
            "section",
            format!("mesh/{cube}"),
            json!("Sphere"),
        );
        tool_event(
            MESH_RENDERER_TOOL,
            "section",
            format!("cast_shadows/{cube}"),
            json!("Только тень"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let project = state(engine);
        let node = project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == cube)
            .unwrap();
        assert_eq!(node.asset.as_deref(), Some("__axiom_builtin__/sphere.json"));
        assert_eq!(
            project.meshes.renderers[&cube].cast_shadows,
            axiom_project::ShadowCasting::ShadowsOnly
        );
        // Removing the renderer hides the mesh; adding it back shows it.
        tool_event(
            MESH_RENDERER_TOOL,
            "section",
            format!("remove/{cube}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(state(engine).meshes.without_renderer.contains(&cube));
        let (namespace, renderer, _) = entry("Меш", "Mesh Renderer");
        run_component_entry(&namespace, &renderer);
        assert!(panels.apply(engine));
        assert!(!state(engine).meshes.without_renderer.contains(&cube));
        // A cube has no bones.
        let (namespace, skinned, _) = entry("Меш", "Skinned Mesh Renderer");
        run_component_entry(&namespace, &skinned);
        panels.apply(engine);
        assert!(panels
            .status
            .as_deref()
            .is_some_and(|text| text.contains("bones")));
        panels.status = None;
        // Navigation: an agent following the other cube, an obstacle and
        // a link between them.
        let (namespace, agent, _) = entry("Навигация", "NavMesh Agent");
        run_component_entry(&namespace, &agent);
        let (namespace, link, _) = entry("Навигация", "Off Mesh Link");
        run_component_entry(&namespace, &link);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let (namespace, obstacle, _) = entry("Навигация", "NavMesh Obstacle");
        run_component_entry(&namespace, &obstacle);
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        assert!(session.undo().unwrap());
        panels.refresh(engine);
        let label = format!("Cube {other} ({other})");
        tool_event(
            NAV_AGENT_TOOL,
            "section",
            format!("target/{cube}"),
            json!(label),
        );
        tool_event(
            NAV_AGENT_TOOL,
            "section",
            format!("speed/{cube}"),
            json!(6.0),
        );
        tool_event(
            OFF_MESH_LINK_TOOL,
            "section",
            format!("end/{cube}"),
            json!(label),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let project = state(engine);
        let agent = project.navigation.agents[&cube];
        assert_eq!((agent.target, agent.speed), (Some(other), 6.0));
        assert!(
            agent.base_offset > 0.4,
            "the cube's bottom on the floor: {agent:?}"
        );
        assert_eq!(project.navigation.links[&cube].end, Some(other));
        assert!(project.navigation.has(cube, Nav::NavMeshAgent));
        tool_event(
            NAV_AGENT_TOOL,
            "section",
            format!("remove/{cube}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(!state(engine).navigation.has(cube, Nav::NavMeshAgent));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_tools_add_edit_and_remove_physics_components() {
        use axiom_project::PhysicsKind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-physics-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let ids = [
            "box_collider",
            "sphere_collider",
            "capsule_collider",
            "mesh_collider",
            "terrain_collider",
            "rigidbody_basic",
            "fixed_joint",
            "hinge_joint",
            "spring_joint",
            "character_joint",
            "configurable_joint",
            "articulation_body",
            "constant_force",
            "character_controller",
            "wheel_collider",
            "cloth",
        ];
        for id in ids {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let add = |session: &mut ProjectSession, kind: &str| {
            let request = crate::object_catalog::AddRequest {
                parent: None,
                generation: session.document_generation(),
            };
            let kind = crate::object_catalog::ObjectType::parse(kind).unwrap();
            session.add_object(request, kind).unwrap()
        };
        let door = add(session, "cube");
        let frame = add(session, "cube");
        let hero = add(session, "empty");
        let flag = add(session, "cube");
        session
            .edit_transforms(vec![
                (
                    door,
                    axiom_scene::Transform {
                        translation: [0.0, 1.0, 0.0],
                        ..Default::default()
                    },
                ),
                (
                    frame,
                    axiom_scene::Transform {
                        translation: [3.0, 1.0, 0.0],
                        ..Default::default()
                    },
                ),
                (
                    hero,
                    axiom_scene::Transform {
                        translation: [-3.0, 1.1, 0.0],
                        ..Default::default()
                    },
                ),
                (
                    flag,
                    axiom_scene::Transform {
                        translation: [0.0, 3.0, -4.0],
                        ..Default::default()
                    },
                ),
            ])
            .unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries: Vec<_> = component_entries()
            .into_iter()
            .filter(|(_, _, group)| group == "Физика")
            .collect();
        assert_eq!(
            entries.len(),
            16,
            "{:?}",
            entries
                .iter()
                .map(|e| e.1.label.clone())
                .collect::<Vec<_>>()
        );
        let select = |engine: &mut axiom_core::Engine, id: u32| {
            engine
                .services_mut()
                .get_mut::<ProjectSession>()
                .unwrap()
                .select(Some(id))
                .unwrap();
        };
        let run = |title: &str| {
            let (namespace, entry, _) = entries
                .iter()
                .find(|(_, entry, _)| entry.label == title)
                .unwrap_or_else(|| panic!("{title}"))
                .clone();
            run_component_entry(&namespace, &entry);
        };
        let project = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .clone()
        };
        // The door: a box, a hinge (bringing a Rigidbody) and a push.
        select(engine, door);
        run("Box Collider");
        run("Hinge Joint");
        run("Constant Force");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = project(engine);
        assert_eq!(
            current.collider(door).unwrap().shape,
            axiom_game::ColliderShape::Box
        );
        assert!(
            current.collider(door).unwrap().dynamic,
            "the joint added a Rigidbody"
        );
        assert!(current.physics.has(door, PhysicsKind::HingeJoint));
        panels.refresh(engine);
        tool_event(
            HINGE_JOINT_TOOL,
            "section",
            format!("use_limits/{door}"),
            json!(true),
        );
        tool_event(
            HINGE_JOINT_TOOL,
            "section",
            format!("axis/{door}"),
            json!({"axis": 1, "value": 1.0}),
        );
        tool_event(
            HINGE_JOINT_TOOL,
            "section",
            format!("axis/{door}"),
            json!({"axis": 0, "value": 0.0}),
        );
        tool_event(
            HINGE_JOINT_TOOL,
            "section",
            format!("anchor/{door}"),
            json!({"axis": 2, "value": -0.5}),
        );
        tool_event(
            CONSTANT_FORCE_TOOL,
            "section",
            format!("force/{door}"),
            json!({"axis": 0, "value": 20.0}),
        );
        tool_event(
            BOX_COLLIDER_TOOL,
            "section",
            format!("center/{door}"),
            json!({"axis": 1, "value": 0.1}),
        );
        tool_event(
            RIGIDBODY_TOOL,
            "section",
            format!("lock.3/{door}"),
            json!(true),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = project(engine);
        let hinge = &current.physics.hinge_joints[&door];
        assert!(hinge.use_limits);
        assert_eq!(hinge.axis, [0.0, 1.0, 0.0]);
        assert_eq!(hinge.anchor, [0.0, 0.0, -0.5]);
        assert_eq!(
            current.physics.constant_forces[&door].force,
            [20.0, 0.0, 0.0]
        );
        assert_eq!(
            current.collider(door).unwrap().collider.center,
            [0.0, 0.1, 0.0]
        );
        assert_eq!(current.collider(door).unwrap().physics.locks, 8);
        // The frame: a capsule on its side, connected to the door by a
        // spring joint.
        select(engine, frame);
        run("Capsule Collider");
        run("Spring Joint");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        panels.refresh(engine);
        tool_event(
            CAPSULE_COLLIDER_TOOL,
            "section",
            format!("direction/{frame}"),
            json!("Ось X"),
        );
        let door_label = format!(
            "{} ({door})",
            project(engine)
                .scene
                .nodes
                .iter()
                .find(|n| n.id == door)
                .unwrap()
                .name
        );
        tool_event(
            SPRING_JOINT_TOOL,
            "section",
            format!("connected_body/{frame}"),
            json!(door_label),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = project(engine);
        assert_eq!(
            current.collider(frame).unwrap().collider.direction,
            axiom_game::Axis::X
        );
        assert_eq!(
            current.physics.spring_joints[&frame].connected_body,
            Some(door)
        );
        // The hero: a Character Controller and a collider beside it.
        select(engine, hero);
        run("Character Controller");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        run("Box Collider");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(project(engine).collider(hero).is_some());
        // The flag: cloth on a mesh, with a mesh collider refused nowhere.
        select(engine, flag);
        run("Cloth");
        run("Sphere Collider");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        panels.refresh(engine);
        tool_event(
            CLOTH_TOOL,
            "section",
            format!("pin/{flag}"),
            json!("Углы верха"),
        );
        tool_event(
            SPHERE_COLLIDER_TOOL,
            "section",
            format!("radius/{flag}"),
            json!(0.2),
        );
        tool_event(
            SPHERE_COLLIDER_TOOL,
            "section",
            format!("trigger/{flag}"),
            json!(true),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert_eq!(
            project(engine).physics.cloths[&flag].pin,
            axiom_project::ClothPin::TopCorners
        );
        // The game runs with all of it: the door swings, the cloth hangs.
        let current = project(engine);
        let mut runtime = current.start_portable_game(&root).unwrap();
        for _ in 0..60 {
            runtime.advance(axiom_game::FIXED_DT).unwrap();
        }
        let game = runtime.game();
        assert!(game.cloth_vertices(flag).is_some());
        let swung = game.node_world(door).unwrap().w_axis.truncate();
        assert!(
            (swung - glam::Vec3::new(0.0, 1.0, 0.0)).length() > 0.05,
            "{swung}"
        );
        runtime.shutdown().unwrap();
        // Joint and component removal.
        panels.refresh(engine);
        tool_event(
            HINGE_JOINT_TOOL,
            "section",
            format!("remove/{door}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(!project(engine).physics.has(door, PhysicsKind::HingeJoint));
        // Mesh and Terrain colliders: a mesh object, and the Terrain.
        select(engine, frame);
        tool_event(
            CAPSULE_COLLIDER_TOOL,
            "section",
            format!("remove/{frame}"),
            Value::Null,
        );
        tool_event(
            CAPSULE_COLLIDER_TOOL,
            "section",
            format!("confirm_remove/{frame}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        run("Mesh Collider");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert_eq!(
            project(engine).collider(frame).unwrap().shape,
            axiom_game::ColliderShape::Mesh
        );
        select(engine, hero);
        run("Terrain Collider");
        panels.apply(engine);
        assert!(panels.status.is_some(), "no Terrain, no Terrain Collider");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_tools_add_edit_and_remove_miscellaneous_components() {
        use axiom_project::{ConstraintKind, EffectKind};
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-misc-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let ids = [
            "position_constraint",
            "rotation_constraint",
            "scale_constraint",
            "parent_constraint",
            "aim_constraint",
            "look_at_constraint",
            "animation_legacy",
            "billboard_renderer",
            "sprite_shape_renderer",
            "sprite_mask",
            "particle_system_force_field",
            "wind_zone",
            "grid",
            "volume",
            "terrain",
        ];
        for id in ids {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let add = |session: &mut ProjectSession, kind: &str| {
            let request = crate::object_catalog::AddRequest {
                parent: None,
                generation: session.document_generation(),
            };
            let kind = crate::object_catalog::ObjectType::parse(kind).unwrap();
            session.add_object(request, kind).unwrap()
        };
        let turret = add(session, "cube");
        let target = add(session, "sphere");
        let ground = add(session, "empty");
        session
            .edit_transforms(vec![(
                target,
                axiom_scene::Transform {
                    translation: [4.0, 0.0, 0.0],
                    ..Default::default()
                },
            )])
            .unwrap();
        session.select(Some(turret)).unwrap();
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries: Vec<_> = component_entries()
            .into_iter()
            .filter(|(_, _, group)| group == "Разное")
            .collect();
        assert_eq!(entries.len(), 15);
        let run = |title: &str| {
            let (namespace, entry, _) = entries
                .iter()
                .find(|(_, entry, _)| entry.label == title)
                .unwrap_or_else(|| panic!("{title}"))
                .clone();
            run_component_entry(&namespace, &entry);
        };
        for title in [
            "Position Constraint",
            "Look At Constraint",
            "Animation",
            "Billboard Renderer",
            "Sprite Shape Renderer",
            "Sprite Mask",
            "Particle System Force Field",
            "Wind Zone",
            "Grid",
            "Volume",
        ] {
            run(title);
        }
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let project = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .clone()
        };
        let current = project(engine);
        assert!(current.constraints.has(turret, ConstraintKind::Position));
        assert!(current.animators.legacy.contains_key(&turret));
        for kind in [
            EffectKind::Billboard,
            EffectKind::SpriteShape,
            EffectKind::Volume,
            EffectKind::Grid,
        ] {
            assert!(current.effects.has(turret, kind), "{kind:?}");
        }
        // A source for the Position Constraint, then Activate keeps the pose.
        panels.refresh(engine);
        let label = format!("Sphere {target} ({target})");
        tool_event(
            POSITION_CONSTRAINT_TOOL,
            "section",
            format!("source_add/{turret}"),
            Value::Null,
        );
        tool_event(
            POSITION_CONSTRAINT_TOOL,
            "section",
            format!("source.0/{turret}"),
            json!(label),
        );
        tool_event(
            POSITION_CONSTRAINT_TOOL,
            "section",
            format!("activate/{turret}"),
            Value::Null,
        );
        tool_event(
            ANIMATION_TOOL,
            "section",
            format!("wrap/{turret}"),
            json!("Туда-обратно"),
        );
        tool_event(
            VOLUME_TOOL,
            "section",
            format!("contrast.on/{turret}"),
            json!(true),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = project(engine);
        let position = &current.constraints.position[&turret];
        assert_eq!(position.sources[0].object, Some(target));
        assert!(
            (position.offset[0] + 4.0).abs() < 1e-4,
            "{:?}",
            position.offset
        );
        assert_eq!(
            current.animators.legacy[&turret].wrap,
            axiom_animation::model::Wrap::PingPong
        );
        assert_eq!(current.effects.volumes[&turret].contrast, Some(0.0));
        // A Terrain on an empty object makes its mesh; editing remakes it.
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(ground))
            .unwrap();
        run("Terrain");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let first = project(engine)
            .scene
            .nodes
            .iter()
            .find(|node| node.id == ground)
            .and_then(|node| node.asset.clone())
            .expect("a terrain mesh");
        assert!(
            first.starts_with("Terrains/") && root.join(&first).exists(),
            "{first}"
        );
        panels.refresh(engine);
        tool_event(
            TERRAIN_TOOL,
            "section",
            format!("resolution/{ground}"),
            json!(17),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let second = project(engine)
            .scene
            .nodes
            .iter()
            .find(|node| node.id == ground)
            .and_then(|node| node.asset.clone())
            .unwrap();
        assert_ne!(first, second);
        assert!(!root.join(&first).exists(), "the old mesh is removed");
        tool_event(
            TERRAIN_TOOL,
            "section",
            format!("remove/{ground}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert!(project(engine).empty_nodes.contains(&ground));
        // A Terrain on a mesh object is on a hidden node.
        engine
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap()
            .select(Some(target))
            .unwrap();
        run("Terrain");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let terrain = project(engine).terrain_of(target).unwrap();
        assert_ne!(terrain, target);
        run("Terrain");
        panels.apply(engine);
        assert!(panels.status.is_some(), "one Terrain on an object");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_tools_add_edit_and_remove_tilemap_video_timeline_and_ui_components() {
        use axiom_project::EffectKind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-media-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let ids = [
            "tilemap",
            "tilemap_renderer",
            "video_player",
            "playable_director",
            "ui_document",
            "grid",
        ];
        for id in ids {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        // A tile image and a two-frame clip in the project.
        std::fs::create_dir_all(root.join("Textures")).unwrap();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([40, 200, 60, 255]))
            .save(root.join("Textures/tile.png"))
            .unwrap();
        std::fs::create_dir_all(root.join("Video")).unwrap();
        let frame = |shade: u8| axiom_assets::Texture {
            width: 16,
            height: 16,
            rgba: (0..256).flat_map(|_| [shade, 0, 0, 255]).collect(),
        };
        axiom_assets::video::write_mjpeg_avi(
            &root.join("Video/intro.avi"),
            &[frame(10), frame(240)],
            4,
            90,
        )
        .unwrap();
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let add = |session: &mut ProjectSession, kind: &str, parent: Option<u32>| {
            let request = crate::object_catalog::AddRequest {
                parent,
                generation: session.document_generation(),
            };
            let kind = crate::object_catalog::ObjectType::parse(kind).unwrap();
            session.add_object(request, kind).unwrap()
        };
        let grid = add(session, "empty", None);
        let map = add(session, "empty", Some(grid));
        let screen = add(session, "quad", None);
        let director = add(session, "empty", None);
        let hud = add(session, "empty", None);
        let select = |engine: &mut axiom_core::Engine, id: u32| {
            engine
                .services_mut()
                .get_mut::<ProjectSession>()
                .unwrap()
                .select(Some(id))
                .unwrap();
        };
        let project = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .clone()
        };
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries = component_entries();
        let groups: Vec<&str> = entries.iter().map(|(_, _, group)| group.as_str()).collect();
        for group in ["Tilemap", "Видео", "Playables", "UI Toolkit"] {
            assert!(groups.contains(&group), "{group}: {groups:?}");
        }
        let run = |title: &str| {
            let (namespace, entry, _) = entries
                .iter()
                .find(|(_, entry, _)| entry.label == title)
                .unwrap_or_else(|| panic!("{title}"))
                .clone();
            run_component_entry(&namespace, &entry);
        };
        select(engine, grid);
        run("Grid");
        assert!(panels.apply(engine));
        // Tilemap brings its Tilemap Renderer.
        select(engine, map);
        run("Tilemap");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = project(engine);
        assert!(current.effects.has(map, EffectKind::Tilemap));
        assert!(current.effects.has(map, EffectKind::TilemapRenderer));
        panels.refresh(engine);
        tool_event(
            TILEMAP_TOOL,
            "section",
            format!("tile_add/{map}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        panels.refresh(engine);
        tool_event(
            TILEMAP_TOOL,
            "section",
            format!("tile_image.0/{map}"),
            json!("Textures/tile.png"),
        );
        tool_event(
            TILEMAP_TOOL,
            "section",
            format!("brush_mode/{map}"),
            json!("Рисовать"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        {
            let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
            assert_eq!(
                session.tile_brush(),
                Some(crate::shell::TileBrush {
                    id: map,
                    erase: false
                })
            );
            let context =
                crate::project_commands::effect(session, map, EffectKind::Tilemap).unwrap();
            assert_eq!(context["grid"]["id"], grid);
            assert_eq!(context["brush"], "paint");
            // A stroke of three cells undoes as one step.
            session.begin_edit_group();
            for cell in [[0, 0], [1, 0], [1, 1]] {
                assert!(session.paint_tiles(map, &[cell], false).unwrap());
            }
            session.end_edit_group();
            assert!(!session.paint_tiles(map, &[[1, 1]], false).unwrap());
            assert_eq!(session.project().effects.tilemaps[&map].tiles.len(), 3);
            session.undo().unwrap();
            assert!(session.project().effects.tilemaps[&map].tiles.is_empty());
            session.redo().unwrap();
            assert!(session.paint_tiles(map, &[[0, 0]], true).unwrap());
            assert_eq!(session.project().effects.tilemaps[&map].tiles.len(), 2);
        }
        panels.refresh(engine);
        tool_event(
            TILEMAP_RENDERER_TOOL,
            "section",
            format!("order_in_layer/{map}"),
            json!(3),
        );
        assert!(panels.apply(engine));
        assert_eq!(
            project(engine).effects.tilemap_renderers[&map].order_in_layer,
            3
        );
        // Removing the Tilemap removes its renderer and the brush.
        tool_event(
            TILEMAP_TOOL,
            "section",
            format!("remove/{map}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        let current = project(engine);
        assert!(!current.effects.has(map, EffectKind::TilemapRenderer));
        assert!(engine
            .services()
            .get::<ProjectSession>()
            .unwrap()
            .tile_brush()
            .is_none());
        // Video Player on the quad's material.
        select(engine, screen);
        run("Video Player");
        assert!(panels.apply(engine));
        panels.refresh(engine);
        tool_event(
            VIDEO_PLAYER_TOOL,
            "section",
            format!("clip/{screen}"),
            json!("Video/intro.avi"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let context = crate::project_commands::effect(
            engine.services().get::<ProjectSession>().unwrap(),
            screen,
            EffectKind::Video,
        )
        .unwrap();
        assert_eq!(context["clip_info"]["frames"], 2);
        assert_eq!(context["has_mesh"], true);
        assert!(context["images"]
            .as_array()
            .unwrap()
            .contains(&json!("Video/intro.avi")));
        // A timeline that shows the quad from 0.5 s and signals at 0.25 s.
        select(engine, director);
        run("Playable Director");
        assert!(panels.apply(engine));
        panels.refresh(engine);
        let label = format!(
            "{} ({screen})",
            project(engine)
                .scene
                .nodes
                .iter()
                .find(|node| node.id == screen)
                .unwrap()
                .name
        );
        for (action, value) in [
            (format!("track_add.activation/{director}"), Value::Null),
            (format!("track_target.0/{director}"), json!(label)),
            (format!("clip_add.0/{director}"), Value::Null),
            (format!("clip_start.0.0/{director}"), json!(0.5)),
            (format!("track_add.signal/{director}"), Value::Null),
            (format!("clip_add.1/{director}"), Value::Null),
            (format!("clip_start.1.0/{director}"), json!(0.25)),
        ] {
            tool_event(DIRECTOR_TOOL, "section", action, value);
            assert!(panels.apply(engine));
            assert_eq!(panels.status, None);
            panels.refresh(engine);
        }
        let timeline = project(engine).effects.directors[&director].clone();
        assert_eq!(timeline.tracks.len(), 2);
        assert_eq!(timeline.tracks[0].target, Some(screen));
        assert_eq!(timeline.duration(), 1.5);
        // UI Document with a starter document.
        select(engine, hud);
        run("UI Document");
        assert!(panels.apply(engine));
        panels.refresh(engine);
        tool_event(
            UI_DOCUMENT_TOOL,
            "section",
            format!("create/{hud}"),
            Value::Null,
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let document = project(engine).effects.ui_documents[&hud].source.clone();
        assert_eq!(document, "UI/Document.uxml");
        let source = std::fs::read_to_string(root.join(&document)).unwrap();
        let tree = axiom_game::ui_document::UiTree::parse(&source, |sheet| {
            std::fs::read_to_string(root.join("UI").join(sheet)).ok()
        })
        .unwrap();
        assert!(tree.find("start").is_some());
        // The game plays all of it.
        let mut game = project(engine).start_game(&root).unwrap();
        game.advance(0.3).unwrap();
        let playing = game.game();
        assert!(playing.video_playback(screen).unwrap().playing);
        assert!(playing.director_playback(director).unwrap().playing);
        assert!(
            !playing.render_objects().any(|object| object.node == screen),
            "hidden before its activation clip"
        );
        for _ in 0..4 {
            game.advance(0.1).unwrap();
        }
        let time = game.game().director_playback(director).unwrap().time;
        assert!(
            game.game()
                .render_objects()
                .any(|object| object.node == screen),
            "shown during its clip (timeline at {time} s)"
        );
        game.click_ui_document(hud, "start", None);
        game.advance(0.1).unwrap();
        game.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_tools_add_edit_and_remove_rendering_components() {
        use axiom_project::EffectKind;
        let Some(source) = std::env::var_os("AXIOM_TEST_PLUGINS") else {
            eprintln!("skipped: AXIOM_TEST_PLUGINS not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir().join(format!("axiom-rendering-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for entry in std::fs::read_dir(repo.join("contracts")).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(
                &path,
                root.join("contracts").join(path.file_name().unwrap()),
            )
            .unwrap();
        }
        let kinds = [
            ("flare_layer", "Flare Layer", EffectKind::FlareLayer),
            ("lod_group", "LOD Group", EffectKind::LodGroup),
            ("light_anchor", "Light Anchor", EffectKind::LightAnchor),
            (
                "light_probe_group",
                "Light Probe Group",
                EffectKind::LightProbeGroup,
            ),
            (
                "light_probe_proxy_volume",
                "Light Probe Proxy Volume",
                EffectKind::LightProbeProxyVolume,
            ),
            (
                "occlusion_area",
                "Occlusion Area",
                EffectKind::OcclusionArea,
            ),
            (
                "occlusion_portal",
                "Occlusion Portal",
                EffectKind::OcclusionPortal,
            ),
            (
                "reflection_probe",
                "Reflection Probe",
                EffectKind::ReflectionProbe,
            ),
            ("skybox", "Skybox", EffectKind::Skybox),
            ("sorting_group", "Sorting Group", EffectKind::SortingGroup),
            (
                "sprite_renderer",
                "Sprite Renderer",
                EffectKind::SpriteRenderer,
            ),
            (
                "streaming_controller",
                "Streaming Controller",
                EffectKind::StreamingController,
            ),
            (
                "decal_projector",
                "URP Decal Projector",
                EffectKind::DecalProjector,
            ),
            (
                "canvas_renderer",
                "Canvas Renderer",
                EffectKind::CanvasRenderer,
            ),
            ("text_mesh", "Text Mesh", EffectKind::TextMesh),
        ];
        for id in kinds.iter().map(|(id, _, _)| *id).chain([
            "camera_basic",
            "light_basic",
            "lens_flare_basic",
        ]) {
            let plugin = root.join("plugins").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            for file in ["axiom-plugin.json", "plugin.wasm"] {
                std::fs::copy(source.join(id).join(file), plugin.join(file)).unwrap();
            }
            axiom_wasm::approve(&root.join("plugins"), id).unwrap();
        }
        std::fs::create_dir_all(root.join("Sprites")).unwrap();
        image::RgbaImage::from_pixel(50, 100, image::Rgba([200, 60, 40, 255]))
            .save(root.join("Sprites/hero.png"))
            .unwrap();
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let add = |engine: &mut axiom_core::Engine, kind: &str| {
            let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
            let request = crate::object_catalog::AddRequest {
                parent: None,
                generation: session.document_generation(),
            };
            let kind = crate::object_catalog::ObjectType::parse(kind).unwrap();
            session.add_object(request, kind).unwrap()
        };
        let select = |engine: &mut axiom_core::Engine, id: u32| {
            engine
                .services_mut()
                .get_mut::<ProjectSession>()
                .unwrap()
                .select(Some(id))
                .unwrap();
        };
        let project = |engine: &axiom_core::Engine| {
            engine
                .services()
                .get::<ProjectSession>()
                .unwrap()
                .project()
                .clone()
        };
        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        let entries = component_entries();
        let rendering: Vec<String> = entries
            .iter()
            .filter(|(_, _, group)| group == "Рендеринг")
            .map(|(_, entry, _)| entry.label.clone())
            .collect();
        for title in ["Camera", "Light", "Lens Flare"]
            .into_iter()
            .chain(kinds.iter().map(|(_, title, _)| *title))
        {
            assert!(
                rendering.iter().any(|label| label == title),
                "{title}: {rendering:?}"
            );
        }
        let run = |title: &str| {
            let (namespace, entry, _) = entries
                .iter()
                .find(|(_, entry, group)| entry.label == title && group == "Рендеринг")
                .unwrap_or_else(|| panic!("{title}"))
                .clone();
            run_component_entry(&namespace, &entry);
        };
        // A camera object from Add Component, with every camera-side
        // component.
        let eye = add(engine, "empty");
        select(engine, eye);
        run("Camera");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = project(engine);
        assert!(current.cameras.components.contains_key(&eye));
        assert_eq!(current.background(), None, "new cameras draw the sky");
        // Every rendering component goes on an empty object and leaves again.
        let target = add(engine, "empty");
        for (_, title, kind) in kinds {
            let holder = if matches!(
                kind,
                EffectKind::Skybox | EffectKind::FlareLayer | EffectKind::StreamingController
            ) {
                eye
            } else {
                add(engine, "empty")
            };
            select(engine, holder);
            run(title);
            assert!(panels.apply(engine));
            assert_eq!(panels.status, None, "{title}");
            assert!(project(engine).effects.has(holder, kind), "{title}");
        }
        // Light: added from the menu; a Light Anchor moves it.
        let lamp = add(engine, "empty");
        select(engine, lamp);
        run("Light");
        assert!(panels.apply(engine));
        assert!(project(engine).lights.components.contains_key(&lamp));
        run("Light Anchor");
        assert!(panels.apply(engine));
        panels.refresh(engine);
        let label = format!("{} ({target})", {
            let current = project(engine);
            current
                .scene
                .nodes
                .iter()
                .find(|node| node.id == target)
                .unwrap()
                .name
                .clone()
        });
        tool_event(
            LIGHT_ANCHOR_TOOL,
            "section",
            format!("target/{lamp}"),
            json!(label),
        );
        tool_event(
            LIGHT_ANCHOR_TOOL,
            "section",
            format!("distance/{lamp}"),
            json!(10.0),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let current = project(engine);
        let lamp_node = current
            .scene
            .nodes
            .iter()
            .find(|node| node.id == lamp)
            .unwrap();
        let position = glam::Vec3::from_array(lamp_node.transform.translation);
        assert!((position.length() - 10.0).abs() < 1e-3, "{position}");
        assert!(position.y > 4.9, "30° above: {position}");
        // A sprite sized from its pixels.
        let sprite = add(engine, "empty");
        select(engine, sprite);
        run("Sprite Renderer");
        assert!(panels.apply(engine));
        panels.refresh(engine);
        tool_event(
            SPRITE_RENDERER_TOOL,
            "section",
            format!("image/{sprite}"),
            json!("Sprites/hero.png"),
        );
        assert!(panels.apply(engine));
        let context = crate::project_commands::effect(
            engine.services().get::<ProjectSession>().unwrap(),
            sprite,
            EffectKind::SpriteRenderer,
        )
        .unwrap();
        assert_eq!(context["image_size"], json!([50, 100]));
        // The camera's clear flags and removal.
        panels.refresh(engine);
        tool_event(
            CAMERA_TOOL,
            "section",
            format!("clear/{eye}"),
            json!("Цвет"),
        );
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(project(engine).background().is_some());
        tool_event(CAMERA_TOOL, "section", format!("remove/{eye}"), Value::Null);
        assert!(panels.apply(engine));
        assert!(!project(engine).cameras.components.contains_key(&eye));
        // Cameras go on objects with meshes too.
        let cube = add(engine, "cube");
        select(engine, cube);
        run("Camera");
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        assert!(project(engine).cameras.components.contains_key(&cube));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_notes_for_system_roles() {
        assert!(role_note("builder").unwrap().contains("только встроенный"));
        assert!(role_note("scene_view").unwrap().contains("GPU"));
        assert!(role_note("hierarchy").is_none());
    }

    #[test]
    fn tabs_explain_missing_tool_plugins() {
        tools().borrow_mut().active.clear();
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                hierarchy_tab(ui);
                inspector_tab(ui);
                explorer_tab(ui);
            });
        });
    }

    #[test]
    fn deep_trees_are_cut_off() {
        let mut tree = Ui::label("leaf");
        for _ in 0..(MAX_DEPTH + 5) {
            tree = Ui::column([tree]);
        }
        assert!(run(&tree, egui::RawInput::default()).is_empty());
    }

    #[test]
    fn edge_midpoint_lies_between_pins() {
        let m = midpoint(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        assert!((m.x - 50.0).abs() < 1e-3 && (m.y - 25.0).abs() < 1e-3);
    }
}
