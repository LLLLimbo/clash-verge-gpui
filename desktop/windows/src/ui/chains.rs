use clash_verge_app::{ChainAction, Command, Snapshot};
use clash_verge_proxy_view::ProxyGroupView;
use gpui::{
    Context, Div, ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    prelude::FluentBuilder as _, px,
};

use super::{
    Workspace,
    style::{Palette, button, column, label, primary, row, strong},
};
use crate::shell::submit;

pub(super) struct ChainDraft {
    group: String,
    generation: u64,
    nodes: Vec<String>,
    confirm_delete: bool,
}

pub(super) struct ChainEditor {
    owner: WeakEntity<Workspace>,
    nodes: Vec<String>,
}

impl ChainEditor {
    pub(super) fn order(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|node| node == name).map(|index| index + 1)
    }

    pub(super) fn owner(&self) -> WeakEntity<Workspace> {
        self.owner.clone()
    }
}

impl Workspace {
    pub(super) fn start_chain(&mut self, state: &Snapshot, name: &str) {
        self.show_test = false;
        self.chain = Some(ChainDraft {
            group: name.to_owned(),
            generation: state.generation,
            nodes: state
                .chains
                .get(name)
                .map_or_else(Vec::new, |chain| chain.nodes.iter().map(ToString::to_string).collect()),
            confirm_delete: false,
        });
    }

    fn draft(&self, name: &str, generation: u64) -> Option<&ChainDraft> {
        self.chain
            .as_ref()
            .filter(|draft| draft.generation == generation && draft.group == name)
    }

    pub(super) fn toggle_hop(&mut self, node: &str, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.chain {
            if let Some(index) = draft.nodes.iter().position(|name| name == node) {
                draft.nodes.remove(index);
            } else {
                draft.nodes.push(node.to_owned());
            }
            draft.confirm_delete = false;
            cx.notify();
        }
    }

    pub(super) fn chain_editor(&self, name: &str, generation: u64, cx: &Context<Self>) -> Option<ChainEditor> {
        self.draft(name, generation).map(|draft| ChainEditor {
            owner: cx.weak_entity(),
            nodes: draft.nodes.clone(),
        })
    }

    pub(super) fn chain_button(
        &self,
        state: &Snapshot,
        name: &str,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl gpui::IntoElement + use<> {
        let group = name.to_owned();
        let generation = state.generation;
        let editing = self.draft(name, generation).is_some();
        button(
            "chain",
            if editing { "x" } else { "link" },
            if editing { "收起" } else { "代理链" },
            p,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if editing {
                this.chain = None;
            } else {
                this.start_chain(&cx.global::<crate::shell::Shell>().state, &group);
            }
            cx.notify();
        }))
    }

    pub(super) fn chain_panel(
        &self,
        state: &Snapshot,
        selected: &ProxyGroupView,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let name = selected.name.as_str();
        let generation = state.generation;
        let draft = self.draft(name, generation)?;
        let saved = state.chains.get(name);
        let active = saved.is_some_and(|chain| selected.now.as_ref() == Some(&chain.name));
        let modified = saved.is_none_or(|chain| {
            !chain
                .nodes
                .iter()
                .map(|node| node.as_str())
                .eq(draft.nodes.iter().map(String::as_str))
        });
        let path = if draft.nodes.is_empty() {
            "按入口到出口的顺序选择至少两个节点".to_owned()
        } else {
            draft.nodes.join(" → ")
        };
        let connect = Command::SetChain {
            group: name.to_owned(),
            action: ChainAction::Connect(draft.nodes.clone()),
        };
        let disconnect = Command::SetChain {
            group: name.to_owned(),
            action: ChainAction::Disconnect,
        };
        let delete = Command::SetChain {
            group: name.to_owned(),
            action: ChainAction::Delete,
        };
        let confirm = draft.confirm_delete;
        Some(
            column()
                .flex_shrink_0()
                .gap(px(9.))
                .p(px(11.))
                .rounded(px(10.))
                .bg(p.pale)
                .child(
                    row()
                        .gap(px(9.))
                        .child(strong(path, 13., p.text).min_w_0().flex_1().truncate())
                        .when(!draft.nodes.is_empty(), |line| {
                            line.child(button("chain-clear", "rotate-ccw", "重选", p).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(draft) = &mut this.chain {
                                        draft.nodes.clear();
                                        draft.confirm_delete = false;
                                        cx.notify();
                                    }
                                },
                            )))
                        }),
                )
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            label(format!("{} 跳", draft.nodes.len()), 12., p.muted)
                                .min_w_0()
                                .flex_1(),
                        )
                        .when(saved.is_some(), |line| {
                            line.child(
                                button("chain-remove", "trash", if confirm { "确认删除" } else { "删除" }, p).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if confirm {
                                            this.chain = None;
                                            submit(generation, delete.clone(), cx);
                                        } else if let Some(draft) = &mut this.chain {
                                            draft.confirm_delete = true;
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                        })
                        .when(active, |line| {
                            line.child(
                                button("chain-disconnect", "unlink", "断开", p)
                                    .on_click(move |_, _, cx| submit(generation, disconnect.clone(), cx)),
                            )
                        })
                        .when(draft.nodes.len() >= 2 && (!active || modified), |line| {
                            line.child(
                                primary("chain-apply", "check", "连接")
                                    .on_click(move |_, _, cx| submit(generation, connect.clone(), cx)),
                            )
                        }),
                ),
        )
    }
}
