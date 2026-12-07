use std::mem;

use crate::{
    ast::RegionNode,
    compile::{Program, RegionProgram},
    extend::DirectiveOutput,
    region::{
        Prologue, Region, RegionMode, RegionPrologue, RegionSelection, RegionState,
        RenderedRegionBody, TrustedViewKey, invalid_selection, source_revision,
    },
    value::check_owned_layer,
};

use super::*;

struct Call<'r, 'a> {
    owner: &'r Program,
    body: &'r RegionProgram,
    selection: Option<&'r RegionSelection>,
    state: RegionState,
    directive_source: &'r DirectiveSource<'r>,
    caller: Option<&'r mut Evaluator<'a>>,
}

impl<'a, L: Loader> Renderer<'_, 'a, L> {
    pub(crate) fn prepare_region(
        mut self,
        selection: &RegionSelection,
        state: &RegionState,
        precharged: bool,
    ) -> Result<super::PreparedResponse> {
        // Charge even an invalid selection, before any loader or compilation work.
        if !precharged {
            self.budget.charge_expansion(1)?;
        }
        let _depth = self.budget.enter_view(None)?;
        let result = self.selected_region(selection, state);
        result.map_err(|error| self.diagnostic(error))
    }

    fn selected_region(
        &mut self,
        selection: &RegionSelection,
        state: &RegionState,
    ) -> Result<super::PreparedResponse> {
        let key = selection.view.0.as_ref();
        let origin_matches = match (self.env.region_identity, &selection.bound) {
            (Some(identity), Some(bound)) => {
                bound.identity.matches(identity) && bound.plain_text == self.env.is_plain_text()
            }
            (None, None) => true,
            _ => false,
        };
        if !origin_matches
            || !self.env.extensions.region_views.contains(key)
            || self.env.directives.compile_config != selection.config
        {
            return Err(invalid_selection());
        }
        let source = if let Some(bound) = &selection.bound {
            self.env.loader.load_region_source(key, bound.root_lookup)?
        } else {
            self.env.loader.load(key)?
        };
        self.frames.push(Frame {
            name: source.name.clone(),
            span: None,
        });
        let result = (|| {
            if source_revision(&source) != selection.source_revision {
                return Err(invalid_selection());
            }
            let program = self.program(&source).map_err(|error| {
                if matches!(
                    error.kind,
                    ErrorKind::Lex | ErrorKind::Parse | ErrorKind::Compile
                ) {
                    let mut stale = invalid_selection();
                    stale.span = error.span;
                    stale
                } else {
                    error
                }
            })?;
            let program = program.for_render(self.structural_render.is_some())?;
            if program.revision != Some((selection.source_revision, selection.revision)) {
                return Err(invalid_selection());
            }
            let body = program
                .regions(false)
                .and_then(|regions| regions.entry(selection.entry))
                .filter(|entry| {
                    let opener = entry.syntax.opener;
                    entry.syntax.kind == *selection.kind
                        && (opener.start, opener.end) == selection.opener
                        && (entry.syntax.closer.start, entry.syntax.closer.end) == selection.closer
                })
                .ok_or_else(invalid_selection)?;
            let mut out = Buffer::default();
            self.invoke_region(
                Call {
                    owner: program,
                    body,
                    selection: Some(selection),
                    state: state.clone(),
                    directive_source: &DirectiveSource::new(&source, Some(key)),
                    caller: None,
                },
                &mut out,
            )?;
            Ok(out.prepare(self.request))
        })()
        .map_err(|error| self.region_chain(error));
        self.frames.pop();
        result
    }

    pub(super) fn inline_region(
        &mut self,
        region: &RegionNode,
        eval: &mut Evaluator<'a>,
        state: &ViewState<'a, '_>,
        out: &mut Buffer,
    ) -> Result<()> {
        let owner = state.program.ok_or_else(invalid_selection)?;
        let regions = owner.regions(true).ok_or_else(invalid_selection)?;
        let entry = regions.index(region.opener).ok_or_else(invalid_selection)?;
        let body = regions.entry(entry).ok_or_else(invalid_selection)?;
        let directive_source = state.directive_source.ok_or_else(invalid_selection)?;
        let selection = directive_source.loader_key.and_then(|key| {
            let (source_revision, revision) = owner.revision?;
            let key = self.env.extensions.region_views.get(key)?;
            Some(RegionSelection {
                bound: self
                    .env
                    .region_identity
                    .filter(|_| self.mint_bound_region_selections)
                    .map(|identity| crate::region::BoundRegion {
                        identity,
                        plain_text: self.env.is_plain_text(),
                        root_lookup: self
                            .env
                            .loader
                            .region_source_uses_root_lookup(key, directive_source.source),
                    }),
                view: TrustedViewKey(Arc::clone(key)),
                source_revision,
                revision,
                kind: Arc::from(region.kind.as_str()),
                entry,
                config: self.env.directives.compile_config.clone(),
                opener: (region.opener.start, region.opener.end),
                closer: (region.closer.start, region.closer.end),
            })
        });
        self.invoke_region(
            Call {
                owner,
                body,
                selection: selection.as_ref(),
                state: self.region_state.clone().unwrap_or_default(),
                directive_source,
                caller: Some(eval),
            },
            out,
        )
    }

    fn invoke_region(&mut self, call: Call<'_, 'a>, out: &mut Buffer) -> Result<()> {
        let syntax = &call.body.syntax;
        let mode = if call.caller.is_some() {
            RegionMode::Inline
        } else {
            RegionMode::Standalone
        };
        self.frames.push(Frame {
            name: format!("@{}", syntax.kind),
            span: Some(syntax.opener),
        });
        let result = (|| {
            self.budget.charge_work(1)?;
            let budget = self.budget.clone();
            let _depth = if mode == RegionMode::Inline {
                Some(budget.enter_view(Some(syntax.opener))?)
            } else {
                // A standalone invocation already entered depth before loading.
                None
            };
            let callback = self
                .env
                .extensions
                .regions
                .get(&syntax.kind)
                .cloned()
                .ok_or_else(invalid_selection)?;
            let effective = self.callback_request_owner(true)?.cloned();
            let request = effective.as_deref().unwrap_or(self.request);
            let double_encode = self.env.options.double_encode;
            let marked_writer = self.marker_config.is_some();
            let mut render = |scope, prologue: Option<&mut Prologue<'_, 'a>>, marked| {
                self.region_body(
                    (call.owner, mode),
                    call.body,
                    call.directive_source,
                    call.state.clone(),
                    scope,
                    (prologue, marked),
                )
                .map_err(|error| self.region_chain(at(error, syntax.opener)))
            };
            let bound_selection = call.selection.filter(|selection| selection.bound.is_some());
            let unbound = bound_selection.map(|selection| RegionSelection {
                bound: None,
                ..selection.clone()
            });
            callback(&mut Region {
                kind: &syntax.kind,
                mode,
                span: syntax.opener,
                args: &syntax.args,
                selection: unbound.as_ref().or(call.selection),
                bound_selection,
                state: &call.state,
                request,
                caller: call.caller,
                render: &mut render,
                output: DirectiveOutput {
                    text: &mut out.text,
                    parents: &mut out.parents,
                    markers: marked_writer.then_some(&mut out.markers),
                    budget: &budget,
                    double_encode,
                },
            })
        })()
        .map_err(|error| self.region_chain(at(error, syntax.opener)));
        self.frames.pop();
        result
    }

    fn region_body(
        &mut self,
        (owner, mode): (&Program, RegionMode),
        body: &RegionProgram,
        directive_source: &DirectiveSource<'_>,
        mut state: RegionState,
        scope: ValueMap<'a>,
        (prologue, marked): (Option<&mut Prologue<'_, 'a>>, bool),
    ) -> Result<RenderedRegionBody> {
        if self.env.plain_text {
            return Err(fault("a region cannot capture HTML in a plain-text render"));
        }
        self.budget.charge_expansion(1)?;
        // The package layer is region-local. A zero shared-layer boundary still
        // keeps request facts visible to isolated descendants.
        let mut eval = self
            .env
            .evaluator(
                [check_owned_layer(scope)?],
                self.callback_request(true)?,
                self.budget.clone(),
            )
            .retain_shared_layers(Some(0));
        let restored_top_level = if mode == RegionMode::Standalone
            && let Some(top_level) = self.top_level.as_mut()
        {
            eval.install_top_level(top_level)?;
            true
        } else {
            false
        };
        let result = (|| {
            let regions = owner
                .regions(mode == RegionMode::Inline)
                .ok_or_else(invalid_selection)?;
            regions.apply_imports(body, &mut eval);
            if let Some(prologue) = prologue {
                prologue(&mut RegionPrologue {
                    evaluator: &mut eval,
                    args: &body.syntax.args,
                    state: &mut state,
                })?;
            }
            let (_, registration) = self
                .env
                .directives
                .compile_config
                .regions()
                .get(&body.syntax.kind)
                .ok_or_else(invalid_selection)?;
            let completion = registration
                .early_completion_allowed()
                .then(|| Rc::new(Cell::new(false)));
            let previous_completion = mem::replace(&mut self.region_completion, completion);
            let previous_state = self.region_state.replace(state);
            let slots = mem::take(&mut self.slots);
            let component_data = mem::take(&mut self.component_data);
            let translation_replacements = self.translation_replacements.take();
            let mut run = |renderer: &mut Self| {
                let mut out = renderer.buffers.pop().unwrap_or_default();
                out.region_output = true;
                let mut view = ViewState {
                    program: Some(owner),
                    rows: Some(&body.rows),
                    directive_source: Some(directive_source),
                    ..ViewState::default()
                };
                let flow = renderer.nodes(&body.syntax.body, &mut eval, &mut view, &mut out)?;
                out.region_output = false;
                if matches!(flow, Flow::Break(_) | Flow::Continue(_)) {
                    return Err(fault("break or continue crosses a region boundary"));
                }
                renderer
                    .finalize_view(out, view, body.layout_separator, &mut eval, flow)
                    .map(|mut buffer| RenderedRegionBody {
                        parents: mem::take(&mut buffer.parents),
                        output: buffer.prepare(renderer.request),
                        budget: renderer.budget.identity(),
                    })
            };
            let result = match (mode, marked) {
                (RegionMode::Standalone, true) => run(self),
                (RegionMode::Standalone, false) => {
                    // A selected response may observe facts from its owning program,
                    // while plain region callbacks still receive a clean RenderedBody.
                    let marker_config = self.marker_config.take();
                    let result = run(self);
                    self.marker_config = marker_config;
                    result
                }
                (RegionMode::Inline, true) => {
                    // Inline marked bodies forward marker sites without mutating
                    // request-local smart-key frames or exposing mount ordinals.
                    let structural_render = self.structural_render.take();
                    let structural_response = mem::replace(&mut self.structural_response, false);
                    let result = run(self);
                    self.structural_render = structural_render;
                    self.structural_response = structural_response;
                    result
                }
                (RegionMode::Inline, false) => self.without_structural(run),
            };
            self.translation_replacements = translation_replacements;
            self.component_data = component_data;
            self.slots = slots;
            self.region_state = previous_state;
            self.region_completion = previous_completion;
            result
        })();
        if restored_top_level {
            self.top_level = Some(eval.take_top_level());
        }
        result
    }

    fn region_chain(&self, mut error: Error) -> Error {
        if error.chain.is_empty() {
            error.chain.clone_from(&self.frames);
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        engine::{Environment, Limits, RenderBudget, RequestContext},
        loader::MemoryLoader,
        region::Registration,
    };

    #[test]
    fn region_tokens_keep_directive_spans_and_newline_flags() {
        use crate::{
            ast::DirectiveName,
            lexer::{DirectiveTable, Mode, TokenKind, lex},
        };

        let mut table = DirectiveTable::new();
        table.register_region("part", "endpart", Registration::new("test", "1"));
        let source = concat!(
            "{{-- @part() @endpart --}}@verbatim @part() @endpart @endverbatim",
            " @@part() @part('x')\r\nbody.\r\n@endpart\n",
        );
        let tokens = lex(FileId(7), source, &table, Mode::Template);
        assert!(tokens.errors.is_empty());
        let regions: Vec<_> = tokens
            .tokens
            .iter()
            .filter(|token| {
                matches!(
                    token.kind,
                    TokenKind::Directive(
                        DirectiveName::RegionOpen(..) | DirectiveName::RegionClose(_),
                        _
                    )
                )
            })
            .collect();
        let [open, close] = regions.as_slice() else {
            panic!("expected exactly one unmasked region: {regions:?}");
        };
        assert_eq!(open.span.file, FileId(7));
        assert_eq!(open.span.slice(source), Some("@part('x')"));
        assert_eq!(close.span.slice(source), Some("@endpart"));
        assert!(open.consumes_newline && close.consumes_newline);
        assert!(matches!(
            open.kind,
            TokenKind::Directive(DirectiveName::RegionOpen(..), Some(args))
                if args.slice(source) == Some("'x'")
        ));
    }

    #[test]
    fn selected_response_uses_the_owning_programs_mount_sequence() -> Result<()> {
        use crate::extend::{
            MountSelection, StructuralFrameState, StructuralInstrumentation, StructuralRender,
        };
        use std::sync::Mutex;

        let selected = Arc::new(Mutex::new(None));
        let env = Environment::builder(MemoryLoader::new().view(
            "page",
            "@mount|@part() wire:key=\"selected\" @mount @endpart",
        ))
        .region_view("page")
        .region_fn("part", "endpart", Registration::new("test.regions", "1"), {
            let selected = selected.clone();
            move |region| {
                let mut saved = selected.lock().unwrap();
                *saved = region.selection().cloned();
                drop(saved);
                let body = region.render_body_plain(Default::default())?;
                region.out().write_body(body)
            }
        })?
        .structural_instrumentation(
            StructuralInstrumentation::new(Registration::new("test.keys", "1")).smart_keys(
                MountSelection::default()
                    .directive("mount")
                    .observe_attribute("wire:key"),
            ),
        )?
        .directive_fn("mount", |_, out, cx| {
            if let Some(site) = cx.mount_site() {
                assert_eq!(site.source_identity(), "page");
                assert_eq!(site.ordinal(), 1);
                assert!(cx.structural_frames().is_some_and(|frames| {
                    frames
                        .root_to_current()
                        .last()
                        .is_some_and(|frame| frame.attribute().is_some())
                }));
                out.raw("observed")
            } else {
                Ok(())
            }
        })?
        .build();

        env.render("page", Default::default())?;
        let selection = selected.lock().unwrap().take().unwrap();
        let request = RequestContext {
            budget: Some(
                RenderBudget::new(Limits::default()).with_extension(
                    StructuralRender::new()
                        .frames(true)
                        .frame_state(StructuralFrameState::new()),
                ),
            ),
            ..RequestContext::default()
        };
        let state = RegionState::default();
        let clean = env.render_region(&selection, &state, &request)?;
        assert!(!clean.contains("observed"));
        let response = Renderer::new(&env, &request)
            .response_mode()?
            .prepare_region(&selection, &state, false)?;
        let response = response.into_clean_text();
        assert!(response.contains("observed"));
        assert_eq!(response.replace("observed", ""), clean);
        Ok(())
    }

    #[test]
    fn reminted_regions_match_root_loop_boundaries_and_key_frames() -> Result<()> {
        use crate::{
            extend::{
                MountSelection, ObservedAttribute, StructuralFrameState, StructuralInstrumentation,
                StructuralRender,
            },
            region::RegionEntry,
        };
        use std::sync::Mutex;

        let bodies = [
            "@foreach(i in [1,2])X@endforeach| @endforeach|@mount ",
            "<main wire:key=\"outer\">@foreach(i in [1,2]) wire:key=\"{{ i }}\" @mount X@endforeach| @endforeach|@mount</main>",
        ];
        let wrapped = bodies
            .iter()
            .map(|body| format!("@part(){body}@endpart|"))
            .collect::<String>();
        let selections = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let env = Environment::builder(
            MemoryLoader::new()
                .view("page", wrapped)
                .view("root-first", bodies[0])
                .view("root-second", bodies[1]),
        )
        .region_view("page")
        .bind_region_selections()
        .region_fn("part", "endpart", Registration::new("test.regions", "1"), {
            let selections = selections.clone();
            move |region| {
                if region.mode() == RegionMode::Inline
                    && let Some(selection) = region.bound_selection()
                {
                    selections
                        .lock()
                        .unwrap()
                        .push(selection.descriptor().unwrap());
                }
                let body = region.render_body_plain(Default::default())?;
                region.out().write_body(body)
            }
        })?
        .directive_fn("mount", {
            let seen = seen.clone();
            move |_, _, cx| {
                if let Some(frames) = cx.structural_frames() {
                    seen.lock().unwrap().push(
                        frames
                            .root_to_current()
                            .iter()
                            .map(|frame| {
                                let key = match frame.attribute() {
                                    Some(ObservedAttribute::Text { value, .. }) => {
                                        Some(value.to_owned())
                                    }
                                    _ => None,
                                };
                                (key, frame.iteration_index(), frame.nested_loop_ordinal())
                            })
                            .collect::<Vec<_>>(),
                    );
                }
                Ok(())
            }
        })?
        .structural_instrumentation(
            StructuralInstrumentation::new(Registration::new("test.keys", "1")).smart_keys(
                MountSelection::default()
                    .directive("mount")
                    .observe_attribute("wire:key"),
            ),
        )?
        .build();

        let request = || RequestContext {
            budget: Some(
                RenderBudget::new(Limits::default()).with_extension(
                    StructuralRender::new()
                        .frames(true)
                        .frame_state(StructuralFrameState::new()),
                ),
            ),
            ..Default::default()
        };
        let inline = env
            .__adapter_prepare_response("page", [], &request(), None)?
            .into_clean_text();
        assert_eq!(
            inline,
            env.render_layers_without_bound_region_selections(
                "page",
                [],
                &RequestContext::default(),
            )?
        );
        assert!(
            seen.lock().unwrap().is_empty(),
            "inline regions remain clean captures"
        );
        let descriptors = mem::take(&mut *selections.lock().unwrap());
        assert_eq!(descriptors.len(), bodies.len());
        for (root, descriptor) in ["root-first", "root-second"].into_iter().zip(descriptors) {
            let expected = env
                .__adapter_prepare_response(root, [], &request(), None)?
                .into_clean_text();
            let expected_frames = mem::take(&mut *seen.lock().unwrap());
            assert_eq!(expected_frames.last().unwrap().len(), 1);
            assert_eq!(expected_frames.last().unwrap()[0].1, None);
            if root == "root-first" {
                assert_eq!(expected, "X@endforeach| X@endforeach| | ");
            } else {
                assert_eq!(expected_frames[0][1].0.as_deref(), Some("1"));
                assert_eq!(expected_frames[1][1].0.as_deref(), Some("2"));
                assert_eq!(expected_frames[2][0].0.as_deref(), Some("outer"));
            }
            let request = request();
            let selected =
                RegionEntry::charge(request.budget.clone().unwrap())?.remint(&env, &descriptor)?;
            let actual = RegionEntry::charge(request.budget.clone().unwrap())?
                .__adapter_prepare_response(&env, &selected, &RegionState::default(), &request)?
                .into_clean_text();
            assert_eq!(actual, expected, "{root}");
            assert_eq!(
                mem::take(&mut *seen.lock().unwrap()),
                expected_frames,
                "{root}"
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_unknown_entry_and_kind_before_callbacks() {
        let loader = MemoryLoader::new().view("page", "@part(){{ 'body' }}@endpart");
        let env = Environment::builder(loader)
            .region_view("page")
            .region_fn("part", "endpart", Registration::new("test", "1"), |_| {
                panic!("unknown entries must not invoke a callback");
            })
            .unwrap()
            .build();
        let source = env.loader.load("page").unwrap();
        let program = env.cached_program(&source, FileId(0)).unwrap();
        let (source_revision, revision) = program.revision.unwrap();
        let syntax = &program.regions(false).unwrap().entry(0).unwrap().syntax;
        let opener = syntax.opener;
        for (entry, kind) in [(1, "part"), (0, "other")] {
            let selection = RegionSelection {
                bound: None,
                view: TrustedViewKey(Arc::from("page")),
                source_revision,
                revision,
                kind: Arc::from(kind),
                entry,
                config: env.directives.compile_config.clone(),
                opener: (opener.start, opener.end),
                closer: (syntax.closer.start, syntax.closer.end),
            };
            assert_eq!(
                env.render_region(
                    &selection,
                    &RegionState::default(),
                    &RequestContext::default()
                )
                .unwrap_err()
                .kind,
                ErrorKind::Load
            );
        }
    }
}
