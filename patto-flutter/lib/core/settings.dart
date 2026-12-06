import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'synology_photos.dart';
import 'workspace.dart';

/// Everything the user configures. Access tokens are the only secrets and are
/// kept out of shared preferences.
@immutable
class Settings {
  const Settings({
    this.workspaces = const [],
    this.activeWorkspaceId,
    this.authorName = '',
    this.authorEmail = '',
    this.themeMode = ThemeMode.system,
    this.fontScale = 1.0,
    this.inboxNoteName = defaultInboxNoteName,
    this.synologyPhotos = const SynologyPhotosAccount(),
  });

  /// The smallest and largest note text the appearance setting offers.
  static const minFontScale = 0.8;
  static const maxFontScale = 1.8;

  static const defaultInboxNoteName = 'Inbox';

  /// Mirrors the Rust core's note-name rule (no escaping the root, no hidden
  /// or git-internal segments) and adds `#`, which separates a note from an
  /// anchor in `[note#anchor]` and so could never be linked to. The core's
  /// `note_name_to_rel_path` stays the authority where it can be called.
  static bool isValidInboxNoteName(String name) {
    final trimmed = name.trim();
    if (trimmed.isEmpty || trimmed.contains('#')) return false;
    if (trimmed.startsWith('/') || trimmed.contains(r'\')) return false;
    return trimmed
        .split('/')
        .every(
          (seg) =>
              seg.isNotEmpty &&
              seg != '.' &&
              seg != '..' &&
              !seg.startsWith('.') &&
              !seg.endsWith(' '),
        );
  }

  final List<Workspace> workspaces;

  /// Null before the first workspace is added, or if the active one was
  /// deleted and none was chosen to replace it.
  final String? activeWorkspaceId;

  /// Commit identity, shared by every workspace.
  final String authorName;
  final String authorEmail;

  final ThemeMode themeMode;

  /// Multiplier for note text, applied in the note view and the editor.
  final double fontScale;

  /// The note that inbox posts are appended to.
  final String inboxNoteName;

  /// Optional Synology Photos credentials for private embed links.
  final SynologyPhotosAccount synologyPhotos;

  /// The identity commits are made under; git refuses an empty one.
  String get commitAuthorName => authorName.isEmpty ? 'Patto' : authorName;
  String get commitAuthorEmail =>
      authorEmail.isEmpty ? 'patto@localhost' : authorEmail;

  Workspace? get active {
    for (final workspace in workspaces) {
      if (workspace.id == activeWorkspaceId) return workspace;
    }
    return workspaces.isEmpty ? null : workspaces.first;
  }

  Settings copyWith({
    List<Workspace>? workspaces,
    String? activeWorkspaceId,
    bool clearActiveWorkspace = false,
    String? authorName,
    String? authorEmail,
    ThemeMode? themeMode,
    double? fontScale,
    String? inboxNoteName,
    SynologyPhotosAccount? synologyPhotos,
  }) {
    return Settings(
      workspaces: workspaces ?? this.workspaces,
      activeWorkspaceId: clearActiveWorkspace
          ? null
          : (activeWorkspaceId ?? this.activeWorkspaceId),
      authorName: authorName ?? this.authorName,
      authorEmail: authorEmail ?? this.authorEmail,
      themeMode: themeMode ?? this.themeMode,
      fontScale: fontScale ?? this.fontScale,
      inboxNoteName: inboxNoteName ?? this.inboxNoteName,
      synologyPhotos: synologyPhotos ?? this.synologyPhotos,
    );
  }

  /// Add a workspace, or replace the one with the same id.
  Settings withWorkspace(Workspace workspace) {
    final next = [...workspaces];
    final at = next.indexWhere((w) => w.id == workspace.id);
    if (at >= 0) {
      next[at] = workspace;
    } else {
      next.add(workspace);
    }
    return copyWith(
      workspaces: next,
      activeWorkspaceId: activeWorkspaceId ?? workspace.id,
    );
  }

  Settings withoutWorkspace(String id) {
    final next = workspaces.where((w) => w.id != id).toList();
    if (activeWorkspaceId != id) {
      return copyWith(workspaces: next);
    }
    if (next.isEmpty) {
      return copyWith(workspaces: next, clearActiveWorkspace: true);
    }
    return copyWith(workspaces: next, activeWorkspaceId: next.first.id);
  }
}

class SettingsStore {
  static const _secure = FlutterSecureStorage();

  static String _tokenKey(String workspaceId) => 'patto.git.token.$workspaceId';

  /// The key used before workspaces existed.
  static const _legacyTokenKey = 'patto.git.token';
  static const _synologyPasswordKey = 'patto.synology.password';
  static const _synologyDeviceIdKey = 'patto.synology.device_id';

  Future<Settings> load() async {
    final prefs = await SharedPreferences.getInstance();

    var workspaces = _readWorkspaces(prefs);
    var activeId = prefs.getString('activeWorkspaceId');

    if (workspaces.isEmpty) {
      final migrated = await _migrateSingleWorkspace(prefs);
      if (migrated != null) {
        workspaces = [migrated];
        activeId = migrated.id;
      }
    }

    workspaces = [
      for (final workspace in workspaces)
        workspace.copyWith(token: await _readToken(workspace.id)),
    ];

    return Settings(
      workspaces: workspaces,
      activeWorkspaceId: activeId,
      authorName: prefs.getString('authorName') ?? '',
      authorEmail: prefs.getString('authorEmail') ?? '',
      themeMode: ThemeMode.values.byName(
        prefs.getString('themeMode') ?? ThemeMode.system.name,
      ),
      fontScale: (prefs.getDouble('fontScale') ?? 1.0).clamp(
        Settings.minFontScale,
        Settings.maxFontScale,
      ),
      inboxNoteName: _noteName(prefs.getString('inboxNoteName')),
      synologyPhotos: SynologyPhotosAccount(
        hosts: prefs.getStringList('synologyHosts') ?? const [],
        account: prefs.getString('synologyAccount') ?? '',
        password: await _readSecret(_synologyPasswordKey),
        deviceId: await _readSecret(_synologyDeviceIdKey),
        deviceName:
            prefs.getString('synologyDeviceName') ??
            SynologyPhotosAccount.defaultDeviceName,
      ),
    );
  }

  static String _noteName(String? value) {
    final trimmed = value?.trim() ?? '';
    return Settings.isValidInboxNoteName(trimmed)
        ? trimmed
        : Settings.defaultInboxNoteName;
  }

  Future<void> save(Settings settings) async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(
      'workspaces',
      jsonEncode([for (final w in settings.workspaces) w.toJson()]),
    );
    if (settings.activeWorkspaceId == null) {
      await prefs.remove('activeWorkspaceId');
    } else {
      await prefs.setString('activeWorkspaceId', settings.activeWorkspaceId!);
    }
    await prefs.setString('authorName', settings.authorName);
    await prefs.setString('authorEmail', settings.authorEmail);
    await prefs.setString('themeMode', settings.themeMode.name);
    await prefs.setDouble('fontScale', settings.fontScale);
    await prefs.setString('inboxNoteName', settings.inboxNoteName);
    await prefs.setStringList('synologyHosts', settings.synologyPhotos.hosts);
    await prefs.setString('synologyAccount', settings.synologyPhotos.account);
    await prefs.setString(
      'synologyDeviceName',
      settings.synologyPhotos.deviceName,
    );
    await _writeSecret(_synologyPasswordKey, settings.synologyPhotos.password);
    await _writeSecret(_synologyDeviceIdKey, settings.synologyPhotos.deviceId);

    for (final workspace in settings.workspaces) {
      await _writeToken(workspace.id, workspace.token);
    }
  }

  /// Forget a workspace's token. The caller removes the workspace itself.
  Future<void> forgetToken(String workspaceId) async {
    try {
      await _secure.delete(key: _tokenKey(workspaceId));
    } on Exception {
      // Nothing to do: a token we cannot delete is one the user can overwrite.
    }
  }

  List<Workspace> _readWorkspaces(SharedPreferences prefs) {
    final raw = prefs.getString('workspaces');
    if (raw == null || raw.isEmpty) return const [];
    try {
      final decoded = jsonDecode(raw) as List<dynamic>;
      return [
        for (final entry in decoded)
          Workspace.fromJson(entry as Map<String, dynamic>),
      ];
    } on Exception {
      // Corrupt preferences must not stop the app from starting.
      return const [];
    }
  }

  /// Turn the settings written by the single-workspace version into the first
  /// workspace, keeping the clone already on disk.
  ///
  /// The new shape is written before the old keys are dropped: this runs once,
  /// and an install that lost both would look like a first run with the notes
  /// still sitting on disk.
  Future<Workspace?> _migrateSingleWorkspace(SharedPreferences prefs) async {
    final repoUrl = prefs.getString('repoUrl');
    if (repoUrl == null) return null;

    final workspace = Workspace(
      id: 'default',
      name: Workspace.nameFromUrl(repoUrl),
      dirName: WorkspaceStorage.legacyDirName,
      repoUrl: repoUrl,
      branch: prefs.getString('branch') ?? '',
      username: prefs.getString('username') ?? '',
    );

    await prefs.setString('workspaces', jsonEncode([workspace.toJson()]));
    await prefs.setString('activeWorkspaceId', workspace.id);

    try {
      final token = await _secure.read(key: _legacyTokenKey);
      if (token != null && token.isNotEmpty) {
        await _secure.write(key: _tokenKey(workspace.id), value: token);
        await _secure.delete(key: _legacyTokenKey);
      }
    } on Exception {
      // The user can re-enter the token; losing it must not block the upgrade.
    }

    for (final key in ['repoUrl', 'branch', 'username']) {
      await prefs.remove(key);
    }
    return workspace;
  }

  Future<String> _readToken(String workspaceId) =>
      _readSecret(_tokenKey(workspaceId));

  Future<void> _writeToken(String workspaceId, String token) =>
      _writeSecret(_tokenKey(workspaceId), token);

  Future<String> _readSecret(String key) async {
    try {
      return await _secure.read(key: key) ?? '';
    } on Exception {
      // A corrupt or unreadable keystore must not block startup; the user can
      // re-enter the secret in settings.
      return '';
    }
  }

  Future<void> _writeSecret(String key, String value) async {
    try {
      if (value.isEmpty) {
        await _secure.delete(key: key);
      } else {
        await _secure.write(key: key, value: value);
      }
    } on Exception {
      // Saving secrets can fail on devices with a broken keystore; the rest of
      // the settings are still worth keeping.
    }
  }
}
