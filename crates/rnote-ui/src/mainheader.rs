// Imports
use crate::{appmenu::RnAppMenu, appwindow::RnAppWindow, canvasmenu::RnCanvasMenu};
use gtk4::{
    Box, Button, CompositeTemplate, EventControllerLegacy, Label, MenuButton, Popover,
    ToggleButton, Widget, gdk, glib, glib::clone, prelude::*, subclass::prelude::*,
};

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/com/github/flxzt/rnote/ui/mainheader.ui")]
    pub(crate) struct RnMainHeader {
        #[template_child]
        pub(crate) headerbar: TemplateChild<adw::HeaderBar>,
        #[template_child]
        pub(crate) main_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub(crate) main_title_unsaved_indicator: TemplateChild<Label>,
        #[template_child]
        pub(crate) left_sidebar_reveal_toggle: TemplateChild<ToggleButton>,
        #[template_child]
        pub(crate) right_sidebar_reveal_toggle: TemplateChild<ToggleButton>,
        #[template_child]
        pub(crate) canvasmenu: TemplateChild<RnCanvasMenu>,
        #[template_child]
        pub(crate) appmenu: TemplateChild<RnAppMenu>,
        #[template_child]
        pub(crate) outils: TemplateChild<MenuButton>,
        #[template_child]
        pub(crate) outils_popover: TemplateChild<Popover>,
        #[template_child]
        pub(crate) outils_box: TemplateChild<Box>,
        #[template_child]
        pub(crate) enregistrer_button: TemplateChild<Button>,
        #[template_child]
        pub(crate) concentration_toggle: TemplateChild<ToggleButton>,
        #[template_child]
        pub(crate) right_buttons_box: TemplateChild<Box>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RnMainHeader {
        const NAME: &'static str = "RnMainHeader";
        type Type = super::RnMainHeader;
        type ParentType = Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for RnMainHeader {
        fn constructed(&self) {
            self.parent_constructed();
        }

        fn dispose(&self) {
            self.dispose_template();
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }
    impl WidgetImpl for RnMainHeader {}
}

glib::wrapper! {
    pub(crate) struct RnMainHeader(ObjectSubclass<imp::RnMainHeader>)
        @extends Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Default for RnMainHeader {
    fn default() -> Self {
        Self::new()
    }
}

impl RnMainHeader {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn headerbar(&self) -> adw::HeaderBar {
        self.imp().headerbar.get()
    }

    pub(crate) fn main_title(&self) -> adw::WindowTitle {
        self.imp().main_title.get()
    }

    pub(crate) fn main_title_unsaved_indicator(&self) -> Label {
        self.imp().main_title_unsaved_indicator.get()
    }

    pub(crate) fn left_sidebar_reveal_toggle(&self) -> ToggleButton {
        self.imp().left_sidebar_reveal_toggle.get()
    }

    pub(crate) fn right_sidebar_reveal_toggle(&self) -> ToggleButton {
        self.imp().right_sidebar_reveal_toggle.get()
    }

    pub(crate) fn canvasmenu(&self) -> RnCanvasMenu {
        self.imp().canvasmenu.get()
    }

    pub(crate) fn appmenu(&self) -> RnAppMenu {
        self.imp().appmenu.get()
    }

    /// Ajoute un bouton en tête du menu des outils.
    pub(crate) fn ajouter_outil(&self, bouton: &impl IsA<Button>, nom: &str) -> Label {
        self.imp().outils_box.prepend(bouton.upcast_ref());
        self.nommer_outil(bouton, nom)
    }

    /// Une ligne du menu : l'icône du bouton, puis son nom. La toucher referme le menu.
    fn nommer_outil(&self, bouton: &impl IsA<Button>, nom: &str) -> Label {
        let bouton: &Button = bouton.upcast_ref();
        let nom = Label::new(Some(nom));
        let ligne = Box::builder().spacing(14).build();
        ligne.append(&gtk4::Image::from_icon_name(&bouton.icon_name().unwrap_or_default()));
        ligne.append(&nom);
        bouton.set_child(Some(&ligne));
        bouton.add_css_class("flat");
        bouton.connect_clicked(clone!(
            #[weak(rename_to=popover)]
            self.imp().outils_popover,
            move |_| popover.popdown()
        ));
        nom
    }

    /// La bulle d'un outil (calendrier, chrono…) s'ouvre sous le bouton du menu, à sa place.
    pub(crate) fn ouvrir_bulle(&self, bulle: &impl IsA<Popover>) {
        let imp = self.imp();
        let bulle: &Popover = bulle.upcast_ref();
        let barre = imp.right_buttons_box.get();
        if bulle.parent().is_none() {
            bulle.set_parent(&barre);
        }
        imp.outils_popover.popdown();
        if let Some(b) = imp.outils.compute_bounds(&barre) {
            let place = gdk::Rectangle::new(
                b.x() as i32,
                b.y() as i32,
                b.width() as i32,
                b.height() as i32,
            );
            bulle.set_pointing_to(Some(&place));
        }
        bulle.popup();
    }

    /// Un doigt sur la barre ne déplace pas la fenêtre : deux doigts bloquaient la souris (défaut de KWin).
    fn bloquer_deplacement_au_doigt(&self) {
        let Some(contenu) = self.headerbar().first_child().and_then(|poignee| poignee.first_child())
        else {
            return;
        };
        let doigt = gtk4::GestureDrag::builder().touch_only(true).build();
        doigt.connect_drag_update(|doigt, _, _| {
            doigt.set_state(gtk4::EventSequenceState::Claimed);
        });
        contenu.add_controller(doigt);
    }

    pub(crate) fn init(&self, appwindow: &RnAppWindow) {
        let imp = self.imp();

        imp.canvasmenu.get().init(appwindow);
        self.nommer_outil(&imp.enregistrer_button.get(), "Enregistrer");
        self.nommer_outil(&imp.left_sidebar_reveal_toggle.get(), "Dossiers");
        self.nommer_outil(&imp.right_sidebar_reveal_toggle.get(), "Dossiers");
        self.nommer_outil(&imp.canvasmenu.menubutton(), "Feuille");
        self.nommer_outil(&imp.concentration_toggle.get(), "Concentration");
        self.bloquer_deplacement_au_doigt();

        // add controllers to elements to prevent accidental resizes: right buttons
        let capture_right = EventControllerLegacy::builder()
            .name("capture_event_right")
            .propagation_phase(gtk4::PropagationPhase::Bubble)
            .build();

        capture_right.connect_event(|_, _| glib::Propagation::Stop);
        imp.right_buttons_box.add_controller(capture_right);
    }
}
