part of 'view.dart';

// --- The cards under the rows ---

extension on _ServerDetailPageState {
  /// A [ServerDetailReadoutCard] whose being open is the page's to keep —
  /// see [_ServerDetailPageState._cardsOpen]. Opened on first use if
  /// [initiallyExpanded], and as [_getInitExpand] says when that is not given.
  Widget _buildReadoutCard({
    required String cardKey,
    required IconData icon,
    required String title,
    String? meta,
    Widget? mark,
    ({String text, ReadoutVerdict tone})? verdict,
    ({String value, String note})? headline,
    Widget? header,
    List<Widget> rows = const [],
    List<Widget> extra = const [],
    String footer = '',
    Widget? inlineFooter,
    VoidCallback? onTap,
    bool? initiallyExpanded,
  }) {
    return ServerDetailReadoutCard(
      icon: icon,
      title: title,
      meta: meta,
      mark: mark,
      verdict: verdict,
      headline: headline,
      header: header,
      rows: rows,
      extra: extra,
      footer: footer,
      inlineFooter: inlineFooter,
      onTap: onTap,
      expanded:
          ServerDetailReadoutCard.expandable(
            onTap: onTap,
            header: header,
            rows: rows,
            extra: extra,
          ) &&
          _cardExpanded(
            cardKey,
            initiallyExpanded ?? _getInitExpand(rows.length),
          ),
      onToggle: () => _rebuild(() => _toggleCard(cardKey)),
      full: _cardsFull.contains(cardKey),
      onFull: () => _rebuild(() => _toggleFull(cardKey)),
    );
  }

  bool _getInitExpand(int len, [int? max]) {
    if (!_collapse) return true;
    if (_size.width > UIs.columnWidth) return true;
    return len > 0 && len <= (max ?? 3);
  }

  void _showClosableDetailDialog({
    required String title,
    required Widget child,
  }) {
    context.showSheet(
      title: title,
      child: child,
      actions: [
        Btn.text(onTap: () => context.popSheet(), text: libL10n.close),
      ],
    );
  }

  static List<({Disk disk, int depth})> _flattenDisks(
    List<Disk> disks, [
    int depth = 0,
  ]) {
    final sorted = [...disks]
      ..sort((a, b) => b.usedPercent.compareTo(a.usedPercent));
    return [
      for (final d in sorted) ...[
        (disk: d, depth: depth),
        if (d.children.isNotEmpty) ..._flattenDisks(d.children, depth + 1),
      ],
    ];
  }

  /// Filesystems and block devices card combining per-mount usage/IO bars with
  /// the block device drawer.
  Widget? _buildStorageCard(
    ServerState srv, {
    List<ffi.PluginInfo> inlinePlugins = const [],
  }) {
    final ss = srv.status;
    final flat = ss.disk.isEmpty ? const <({Disk disk, int depth})>[] : _flattenDisks(ss.disk);
    final blocks = ss.blockDevices;

    if (flat.isEmpty && blocks.isEmpty) {
      return null;
    }

    final title = l10n.filesystems;
    final meta = [
      if (flat.isNotEmpty) l10n.mountsFmt(flat.length),
      if (blocks.isNotEmpty) l10n.devicesFmt(blocks.length),
    ].join(' · ');
    final hasStorageInline = inlinePlugins.any((p) => p.id == 'serverbox.storage');

    void openBlockDevicesSheet() => _showClosableDetailDialog(
      title: l10n.blockDevices,
      child: SizedBox(
        width: double.maxFinite,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              for (final device in blocks)
                ServerDetailBlockDeviceItem(device: device),
            ],
          ),
        ),
      ),
    );

    final rows = [
      for (final entry in flat)
        DetailMountRow(
          disk: entry.disk,
          status: ss,
          depth: entry.depth,
        ),
    ];
    final extra = [
      if (blocks.isNotEmpty)
        DetailBlockDevicesTable(
          devices: blocks,
          onTap: openBlockDevicesSheet,
        ),
    ];
    final inlineFooter = inlinePlugins.isEmpty
        ? null
        : PluginInlineSlotGroup(
            plugins: inlinePlugins,
            serverId: srv.spi.id,
          );
    final initiallyExpanded = _getInitExpand(flat.length, 6);
    if (!hasStorageInline) {
      return _buildReadoutCard(
        cardKey: 'storage',
        icon: Icons.storage_outlined,
        title: title,
        meta: meta,
        rows: rows,
        extra: extra,
        inlineFooter: inlineFooter,
        initiallyExpanded: initiallyExpanded,
      );
    }
    return Consumer(
      builder: (ctx, cardRef, _) {
        final smart = readStorageSmartSummary(cardRef, srv.spi.id);
        final smartVerdict = smart == null
            ? null
            : (
                text: smart.badgeText(ctx.l10n),
                tone: smart.failed > 0
                    ? ReadoutVerdict.bad
                    : smart.warning > 0
                    ? ReadoutVerdict.warn
                    : ReadoutVerdict.ok,
              );
        return _buildReadoutCard(
          cardKey: 'storage',
          icon: Icons.storage_outlined,
          title: title,
          meta: meta,
          verdict: smartVerdict,
          rows: rows,
          extra: extra,
          inlineFooter: inlineFooter,
          initiallyExpanded: initiallyExpanded,
        );
      },
    );
  }

  static bool _isEphemeralIface(String name) =>
      name.startsWith('tap') ||
      name.startsWith('veth') ||
      name.startsWith('fwbr') ||
      name.startsWith('fwpr') ||
      name.startsWith('fwln');

  static String _fmtLinkSpeed(int mbps) {
    if (mbps >= 1000) {
      final gbps = mbps / 1000;
      return gbps == gbps.roundToDouble()
          ? '${gbps.round()}GbE'
          : '${gbps.toStringAsFixed(1)}GbE';
    }
    return '${mbps}M';
  }

  static final _numberedBridgeRe = RegExp(r'^br\d+$');

  static String _ifaceLinkBadge(String name, bool isReal, int? speedMbps) {
    if (name.startsWith('tailscale') || name.startsWith('wg')) return 'WG';
    if (name.startsWith('tap') ||
        name.startsWith('veth') ||
        name.startsWith('fwpr') ||
        name.startsWith('fwln') ||
        name.startsWith('vnet') ||
        name.startsWith('vif')) {
      return 'VM';
    }
    if (name.startsWith('vmbr') ||
        name.startsWith('docker') ||
        name.startsWith('br-') ||
        _numberedBridgeRe.hasMatch(name) ||
        name.startsWith('virbr') ||
        name.startsWith('fwbr') ||
        name.startsWith('cni') ||
        name.startsWith('podman')) {
      return 'Bridge';
    }
    if (speedMbps != null && speedMbps > 0) return _fmtLinkSpeed(speedMbps);
    if (name.startsWith('bond')) return 'Bond';
    if (name.startsWith('wl')) return 'Wi-Fi';
    if (name.startsWith('nic') || name.startsWith('en') || name.startsWith('eth')) {
      return 'NIC';
    }
    return isReal ? 'NIC' : 'Virt';
  }

  /// Per-interface network rates, cumulative traffic, and TCP status pills.
  Widget? _buildNetInterfaces(
    ServerState srv, {
    List<ffi.PluginInfo> inlinePlugins = const [],
  }) {
    final ss = srv.status;
    final ns = ss.netSpeed;
    if (ns.ifaces.isEmpty) return null;
    final realSet = ns.realIfaces.toSet();
    // Read once for each, not at every comparison: a container host has an
    // interface for every container.
    final figures = {
      for (final dev in ns.ifaces)
        dev: (
          speed:
              (ns.speedInBytesOf(device: dev) ?? 0) +
              (ns.speedOutBytesOf(device: dev) ?? 0),
          total:
              (ns.sizeInBytesOf(device: dev) ?? BigInt.zero) +
              (ns.sizeOutBytesOf(device: dev) ?? BigInt.zero),
        ),
    };
    final ifaces = [...ns.ifaces]
      ..sort((a, b) {
        final (speed: sa, total: ta) = figures[a]!;
        final (speed: sb, total: tb) = figures[b]!;
        // Active interfaces (with traffic or live rate) always rank ahead of
        // unused 0 B interfaces (e.g. disconnected Wi-Fi adapters).
        final activeA = (sa > 0 || ta > BigInt.zero) ? 0 : 1;
        final activeB = (sb > 0 || tb > BigInt.zero) ? 0 : 1;
        if (activeA != activeB) return activeA.compareTo(activeB);
        // Keep physical/primary/bridge/VPN interfaces ahead of ephemeral VM
        // tap/veth/firewall ports so the first rows are always the host NICs.
        final ea = _isEphemeralIface(a) ? 1 : 0;
        final eb = _isEphemeralIface(b) ? 1 : 0;
        if (ea != eb) return ea.compareTo(eb);
        final ra = realSet.contains(a) ? 0 : 1;
        final rb = realSet.contains(b) ? 0 : 1;
        if (ra != rb) return ra.compareTo(rb);
        final bySpeed = sb.compareTo(sa);
        if (bySpeed != 0) return bySpeed;
        final byTotal = tb.compareTo(ta);
        if (byTotal != 0) return byTotal;
        return a.compareTo(b);
      });

    return _buildReadoutCard(
      cardKey: 'net_ifaces',
      icon: Icons.lan_outlined,
      title: l10n.networkInterfacesAndTcp,
      meta: l10n.interfacesFmt(ifaces.length),
      header: const DetailNetTableHeader(),
      rows: [
        for (final (i, dev) in ifaces.indexed)
          DetailIfaceRow(
            name: dev,
            subtitle: ss.ifaceAddrs[dev],
            linkType: _ifaceLinkBadge(
              dev,
              realSet.contains(dev),
              ss.ifaceSpeeds[dev],
            ),
            speedIn: ns.speedIn(device: dev),
            speedOut: ns.speedOut(device: dev),
            sizeIn: ns.sizeIn(device: dev),
            sizeOut: ns.sizeOut(device: dev),
            showDivider: i > 0,
          ),
      ],
      extra: [
        if (DetailTcpPillBar.hasData(ss.tcp, ss.tcpStates))
          DetailTcpPillBar(
            tcp: ss.tcp,
            tcpStates: ss.tcpStates,
          ),
      ],
      inlineFooter: inlinePlugins.isEmpty
          ? null
          : PluginInlineSlotGroup(
              plugins: inlinePlugins,
              serverId: srv.spi.id,
            ),
      initiallyExpanded: _getInitExpand(ifaces.length, 6),
    );
  }

  /// Core kernel thermal zones (`/sys/class/thermal`, `hwmon`), rendered as a
  /// multi-column grid alongside detected web apps.
  ({Widget card, bool inlinedWebApps})? _buildSensorsWithServices(
    ServerState srv, {
    List<ffi.PluginInfo> inlinePlugins = const [],
  }) {
    final ss = srv.status;
    final hasTemps = ss.temps.devices.isNotEmpty;
    if (!hasTemps) {
      return null;
    }

    final temps = {for (final d in ss.temps.devices) d: ?ss.temps.get(d)};
    final count = temps.length;
    final webAppState = !_cardsOff.contains(ServerDetailCards.webApps.name)
        ? ref.watch(webAppsProvider(srv.spi.id))
        : null;
    final apps = webAppState?.error == null ? webAppState?.apps : null;
    final inlineApps = apps != null && apps.isNotEmpty;
    final locale = Localizations.localeOf(context).toLanguageTag();
    final scheme = Theme.of(context).colorScheme;

    return (
      card: _buildReadoutCard(
        cardKey: 'sensor',
        icon: Icons.thermostat,
        title: libL10n.sensors,
        meta: l10n.probesFmt(count),
        extra: [
          DetailSensorsGrid(
            temps: temps,
          ),
          if (inlineApps)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 4, 16, 8),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(l10n.webApps, style: UIs.text11Grey),
                  const SizedBox(height: 6),
                  Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [
                      for (final app in apps)
                        () {
                          final status = webAppStatus(app);
                          final dotColor = status.$2.color(scheme);
                          final tip = [
                            status.$1,
                            if (app.failing.isNotEmpty) app.failing.join(', '),
                          ].join(' · ');
                          final chip = InkWell(
                            borderRadius: BorderRadius.circular(6),
                            onTap: app.proxy
                                ? () => openWebApp(ref, srv.spi.id, app.id)
                                : null,
                            child: Container(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 8,
                                vertical: 4,
                              ),
                              decoration: BoxDecoration(
                                color: scheme.onSurface.withValues(
                                  alpha: app.proxy ? 0.05 : 0.025,
                                ),
                                borderRadius: BorderRadius.circular(6),
                                border: Border.all(
                                  color: scheme.outlineVariant.withValues(
                                    alpha: 0.3,
                                  ),
                                  width: 0.7,
                                ),
                              ),
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  Container(
                                    width: 6,
                                    height: 6,
                                    decoration: BoxDecoration(
                                      color: dotColor,
                                      shape: BoxShape.circle,
                                    ),
                                  ),
                                  const SizedBox(width: 5),
                                  Text(
                                    app.titleIn(locale),
                                    style: TextStyle(
                                      fontSize: 11,
                                      fontWeight: FontWeight.w500,
                                      color: scheme.onSurface.withValues(
                                        alpha: app.proxy ? 0.88 : 0.55,
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          );
                          return tip.isEmpty
                              ? chip
                              : Tooltip(message: tip, child: chip);
                        }(),
                    ],
                  ),
                ],
              ),
            ),
        ],
        inlineFooter: inlinePlugins.isEmpty
            ? null
            : PluginInlineSlotGroup(
                plugins: inlinePlugins,
                serverId: srv.spi.id,
              ),
        initiallyExpanded: inlineApps ? true : _getInitExpand(count, 6),
      ),
      inlinedWebApps: inlineApps,
    );
  }

  Widget? _buildPve(ServerState srv) {
    // One primary-key lookup; the row is not part of `Spi`.
    if (Stores.pve.fetch(srv.spi.id) == null) return null;
    void openVirt() {
      ref.read(virtHostRequestProvider.notifier).go(srv.spi.id);
      ref.read(homeTabRequestProvider.notifier).go(AppTab.virt);
    }

    final canQueryVirt =
        srv.client != null ||
        SpiRouteQuery.hasEnabledKind(srv.spi, NodeKind.monitor) ||
        SpiRouteQuery.isLocalServer(srv.spi) ||
        _virtSubscribed.contains(srv.spi.id);
    if (!canQueryVirt) {
      return _buildReadoutCard(
        cardKey: 'pve',
        icon: FontAwesome.server_solid,
        title: 'PVE',
        onTap: openVirt,
      );
    }
    _virtSubscribed.add(srv.spi.id);

    final virt = ref.watch(virtHostProvider(srv.spi.id));
    final guests = [
      for (final g in virt.guests)
        if (!g.template) g,
    ]..sort((a, b) {
        final ra = a.state == VirtGuestState.running ? 0 : 1;
        final rb = b.state == VirtGuestState.running ? 0 : 1;
        if (ra != rb) return ra.compareTo(rb);
        return (a.vmid ?? 0).compareTo(b.vmid ?? 0);
      });

    if (guests.isEmpty) {
      return _buildReadoutCard(
        cardKey: 'pve',
        icon: FontAwesome.server_solid,
        title: 'PVE',
        onTap: openVirt,
      );
    }

    final running = guests
        .where((g) => g.state == VirtGuestState.running)
        .length;
    return _buildReadoutCard(
      cardKey: 'pve',
      icon: FontAwesome.server_solid,
      title: 'PVE',
      meta: l10n.guestsFmt(guests.length),
      verdict: (
        text: l10n.runningCountFmt(running),
        tone: running > 0 ? ReadoutVerdict.ok : ReadoutVerdict.idle,
      ),
      extra: [
        DetailPveGuestsTable(
          guests: guests,
          statsOf: virt.statsOf,
          onTapGuest: (_) => openVirt(),
        ),
      ],
      footer: guests.length > 8
          ? l10n.shownGuestsOfFmt(8, guests.length)
          : '',
      onTap: openVirt,
      initiallyExpanded: true,
    );
  }

  Widget? _buildCustomCmd(ServerState srv) {
    final ss = srv.status;
    if (ss.customCmds.isEmpty) return null;
    return _buildReadoutCard(
      cardKey: 'custom',
      icon: MingCute.command_line,
      title: l10n.customCmd,
      rows: ss.customCmds.entries.map(_buildCustomCmdItem).toList(),
      footer: readoutCountNote(
        ss.customCmds.length,
        l10n.unitCommands,
        full: _cardsFull.contains('custom'),
      ),
      initiallyExpanded: _getInitExpand(ss.customCmds.length),
    );
  }

  Widget _buildCustomCmdItem(MapEntry<String, String> cmd) {
    // A command that printed several lines has only its first on the row; the
    // rest is what tapping opens, because a row is one line by construction.
    // The output keeps the newline it was printed with, so [readoutCommandLines]
    // drops the one at the very end rather than reading it as a second line.
    final lines = readoutCommandLines(cmd.value);
    return ServerDetailReadoutRow(
      k: cmd.key,
      v: lines.first,
      onTap: lines.length > 1 ? () => _onTapCustomItem(cmd) : null,
    );
  }

  void _onTapCustomItem(MapEntry<String, String> cmd) {
    _showClosableDetailDialog(
      title: cmd.key,
      child: SingleChildScrollView(
        child: Text(cmd.value, style: UIs.text13Grey),
      ),
    );
  }
}
