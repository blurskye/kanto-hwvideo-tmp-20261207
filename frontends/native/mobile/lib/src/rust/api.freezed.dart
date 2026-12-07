// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'api.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$AttentionKind {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'AttentionKind()';
}


}

/// @nodoc
class $AttentionKindCopyWith<$Res>  {
$AttentionKindCopyWith(AttentionKind _, $Res Function(AttentionKind) __);
}


/// Adds pattern-matching-related methods to [AttentionKind].
extension AttentionKindPatterns on AttentionKind {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( AttentionKind_BotAsk value)?  botAsk,TResult Function( AttentionKind_Question value)?  question,TResult Function( AttentionKind_FailedRun value)?  failedRun,TResult Function( AttentionKind_Changes value)?  changes,TResult Function( AttentionKind_ConnectorDown value)?  connectorDown,TResult Function( AttentionKind_ScheduleBlocked value)?  scheduleBlocked,TResult Function( AttentionKind_ScheduleConfirm value)?  scheduleConfirm,TResult Function( AttentionKind_SecretExpiring value)?  secretExpiring,TResult Function( AttentionKind_AccountSignIn value)?  accountSignIn,TResult Function( AttentionKind_QuotaLow value)?  quotaLow,TResult Function( AttentionKind_ResetExpiring value)?  resetExpiring,TResult Function( AttentionKind_BrowserTakeover value)?  browserTakeover,required TResult orElse(),}){
final _that = this;
switch (_that) {
case AttentionKind_BotAsk() when botAsk != null:
return botAsk(_that);case AttentionKind_Question() when question != null:
return question(_that);case AttentionKind_FailedRun() when failedRun != null:
return failedRun(_that);case AttentionKind_Changes() when changes != null:
return changes(_that);case AttentionKind_ConnectorDown() when connectorDown != null:
return connectorDown(_that);case AttentionKind_ScheduleBlocked() when scheduleBlocked != null:
return scheduleBlocked(_that);case AttentionKind_ScheduleConfirm() when scheduleConfirm != null:
return scheduleConfirm(_that);case AttentionKind_SecretExpiring() when secretExpiring != null:
return secretExpiring(_that);case AttentionKind_AccountSignIn() when accountSignIn != null:
return accountSignIn(_that);case AttentionKind_QuotaLow() when quotaLow != null:
return quotaLow(_that);case AttentionKind_ResetExpiring() when resetExpiring != null:
return resetExpiring(_that);case AttentionKind_BrowserTakeover() when browserTakeover != null:
return browserTakeover(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( AttentionKind_BotAsk value)  botAsk,required TResult Function( AttentionKind_Question value)  question,required TResult Function( AttentionKind_FailedRun value)  failedRun,required TResult Function( AttentionKind_Changes value)  changes,required TResult Function( AttentionKind_ConnectorDown value)  connectorDown,required TResult Function( AttentionKind_ScheduleBlocked value)  scheduleBlocked,required TResult Function( AttentionKind_ScheduleConfirm value)  scheduleConfirm,required TResult Function( AttentionKind_SecretExpiring value)  secretExpiring,required TResult Function( AttentionKind_AccountSignIn value)  accountSignIn,required TResult Function( AttentionKind_QuotaLow value)  quotaLow,required TResult Function( AttentionKind_ResetExpiring value)  resetExpiring,required TResult Function( AttentionKind_BrowserTakeover value)  browserTakeover,}){
final _that = this;
switch (_that) {
case AttentionKind_BotAsk():
return botAsk(_that);case AttentionKind_Question():
return question(_that);case AttentionKind_FailedRun():
return failedRun(_that);case AttentionKind_Changes():
return changes(_that);case AttentionKind_ConnectorDown():
return connectorDown(_that);case AttentionKind_ScheduleBlocked():
return scheduleBlocked(_that);case AttentionKind_ScheduleConfirm():
return scheduleConfirm(_that);case AttentionKind_SecretExpiring():
return secretExpiring(_that);case AttentionKind_AccountSignIn():
return accountSignIn(_that);case AttentionKind_QuotaLow():
return quotaLow(_that);case AttentionKind_ResetExpiring():
return resetExpiring(_that);case AttentionKind_BrowserTakeover():
return browserTakeover(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( AttentionKind_BotAsk value)?  botAsk,TResult? Function( AttentionKind_Question value)?  question,TResult? Function( AttentionKind_FailedRun value)?  failedRun,TResult? Function( AttentionKind_Changes value)?  changes,TResult? Function( AttentionKind_ConnectorDown value)?  connectorDown,TResult? Function( AttentionKind_ScheduleBlocked value)?  scheduleBlocked,TResult? Function( AttentionKind_ScheduleConfirm value)?  scheduleConfirm,TResult? Function( AttentionKind_SecretExpiring value)?  secretExpiring,TResult? Function( AttentionKind_AccountSignIn value)?  accountSignIn,TResult? Function( AttentionKind_QuotaLow value)?  quotaLow,TResult? Function( AttentionKind_ResetExpiring value)?  resetExpiring,TResult? Function( AttentionKind_BrowserTakeover value)?  browserTakeover,}){
final _that = this;
switch (_that) {
case AttentionKind_BotAsk() when botAsk != null:
return botAsk(_that);case AttentionKind_Question() when question != null:
return question(_that);case AttentionKind_FailedRun() when failedRun != null:
return failedRun(_that);case AttentionKind_Changes() when changes != null:
return changes(_that);case AttentionKind_ConnectorDown() when connectorDown != null:
return connectorDown(_that);case AttentionKind_ScheduleBlocked() when scheduleBlocked != null:
return scheduleBlocked(_that);case AttentionKind_ScheduleConfirm() when scheduleConfirm != null:
return scheduleConfirm(_that);case AttentionKind_SecretExpiring() when secretExpiring != null:
return secretExpiring(_that);case AttentionKind_AccountSignIn() when accountSignIn != null:
return accountSignIn(_that);case AttentionKind_QuotaLow() when quotaLow != null:
return quotaLow(_that);case AttentionKind_ResetExpiring() when resetExpiring != null:
return resetExpiring(_that);case AttentionKind_BrowserTakeover() when browserTakeover != null:
return browserTakeover(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String askId,  String runId,  String botName,  String action,  String? command,  String scope,  bool commandTruncated)?  botAsk,TResult Function( String questionId,  List<QuestionPrompt> prompts,  String? handoff)?  question,TResult Function( String runId,  String title,  String message,  PlatformInt64 settledAt)?  failedRun,TResult Function( String botId,  String projectId,  String revision,  int files,  int added,  int removed,  String? branch,  String? scanFault)?  changes,TResult Function( String connectionId,  String service,  String status,  String explanation)?  connectorDown,TResult Function( String scheduleId,  PlatformInt64 revision,  String title,  String reason)?  scheduleBlocked,TResult Function( String scheduleId,  PlatformInt64 revision,  String occurrenceId,  String title)?  scheduleConfirm,TResult Function( String name,  PlatformInt64? expiresAt,  SecretCondition state)?  secretExpiring,TResult Function( AttentionAccount account)?  accountSignIn,TResult Function( AttentionAccount account,  String window,  double usedPercent,  PlatformInt64? resetsAt)?  quotaLow,TResult Function( AttentionAccount account,  String benefitId,  PlatformInt64 expiresAt)?  resetExpiring,TResult Function( String profile,  BigInt session,  int tab,  String? url,  String reason)?  browserTakeover,required TResult orElse(),}) {final _that = this;
switch (_that) {
case AttentionKind_BotAsk() when botAsk != null:
return botAsk(_that.askId,_that.runId,_that.botName,_that.action,_that.command,_that.scope,_that.commandTruncated);case AttentionKind_Question() when question != null:
return question(_that.questionId,_that.prompts,_that.handoff);case AttentionKind_FailedRun() when failedRun != null:
return failedRun(_that.runId,_that.title,_that.message,_that.settledAt);case AttentionKind_Changes() when changes != null:
return changes(_that.botId,_that.projectId,_that.revision,_that.files,_that.added,_that.removed,_that.branch,_that.scanFault);case AttentionKind_ConnectorDown() when connectorDown != null:
return connectorDown(_that.connectionId,_that.service,_that.status,_that.explanation);case AttentionKind_ScheduleBlocked() when scheduleBlocked != null:
return scheduleBlocked(_that.scheduleId,_that.revision,_that.title,_that.reason);case AttentionKind_ScheduleConfirm() when scheduleConfirm != null:
return scheduleConfirm(_that.scheduleId,_that.revision,_that.occurrenceId,_that.title);case AttentionKind_SecretExpiring() when secretExpiring != null:
return secretExpiring(_that.name,_that.expiresAt,_that.state);case AttentionKind_AccountSignIn() when accountSignIn != null:
return accountSignIn(_that.account);case AttentionKind_QuotaLow() when quotaLow != null:
return quotaLow(_that.account,_that.window,_that.usedPercent,_that.resetsAt);case AttentionKind_ResetExpiring() when resetExpiring != null:
return resetExpiring(_that.account,_that.benefitId,_that.expiresAt);case AttentionKind_BrowserTakeover() when browserTakeover != null:
return browserTakeover(_that.profile,_that.session,_that.tab,_that.url,_that.reason);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String askId,  String runId,  String botName,  String action,  String? command,  String scope,  bool commandTruncated)  botAsk,required TResult Function( String questionId,  List<QuestionPrompt> prompts,  String? handoff)  question,required TResult Function( String runId,  String title,  String message,  PlatformInt64 settledAt)  failedRun,required TResult Function( String botId,  String projectId,  String revision,  int files,  int added,  int removed,  String? branch,  String? scanFault)  changes,required TResult Function( String connectionId,  String service,  String status,  String explanation)  connectorDown,required TResult Function( String scheduleId,  PlatformInt64 revision,  String title,  String reason)  scheduleBlocked,required TResult Function( String scheduleId,  PlatformInt64 revision,  String occurrenceId,  String title)  scheduleConfirm,required TResult Function( String name,  PlatformInt64? expiresAt,  SecretCondition state)  secretExpiring,required TResult Function( AttentionAccount account)  accountSignIn,required TResult Function( AttentionAccount account,  String window,  double usedPercent,  PlatformInt64? resetsAt)  quotaLow,required TResult Function( AttentionAccount account,  String benefitId,  PlatformInt64 expiresAt)  resetExpiring,required TResult Function( String profile,  BigInt session,  int tab,  String? url,  String reason)  browserTakeover,}) {final _that = this;
switch (_that) {
case AttentionKind_BotAsk():
return botAsk(_that.askId,_that.runId,_that.botName,_that.action,_that.command,_that.scope,_that.commandTruncated);case AttentionKind_Question():
return question(_that.questionId,_that.prompts,_that.handoff);case AttentionKind_FailedRun():
return failedRun(_that.runId,_that.title,_that.message,_that.settledAt);case AttentionKind_Changes():
return changes(_that.botId,_that.projectId,_that.revision,_that.files,_that.added,_that.removed,_that.branch,_that.scanFault);case AttentionKind_ConnectorDown():
return connectorDown(_that.connectionId,_that.service,_that.status,_that.explanation);case AttentionKind_ScheduleBlocked():
return scheduleBlocked(_that.scheduleId,_that.revision,_that.title,_that.reason);case AttentionKind_ScheduleConfirm():
return scheduleConfirm(_that.scheduleId,_that.revision,_that.occurrenceId,_that.title);case AttentionKind_SecretExpiring():
return secretExpiring(_that.name,_that.expiresAt,_that.state);case AttentionKind_AccountSignIn():
return accountSignIn(_that.account);case AttentionKind_QuotaLow():
return quotaLow(_that.account,_that.window,_that.usedPercent,_that.resetsAt);case AttentionKind_ResetExpiring():
return resetExpiring(_that.account,_that.benefitId,_that.expiresAt);case AttentionKind_BrowserTakeover():
return browserTakeover(_that.profile,_that.session,_that.tab,_that.url,_that.reason);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String askId,  String runId,  String botName,  String action,  String? command,  String scope,  bool commandTruncated)?  botAsk,TResult? Function( String questionId,  List<QuestionPrompt> prompts,  String? handoff)?  question,TResult? Function( String runId,  String title,  String message,  PlatformInt64 settledAt)?  failedRun,TResult? Function( String botId,  String projectId,  String revision,  int files,  int added,  int removed,  String? branch,  String? scanFault)?  changes,TResult? Function( String connectionId,  String service,  String status,  String explanation)?  connectorDown,TResult? Function( String scheduleId,  PlatformInt64 revision,  String title,  String reason)?  scheduleBlocked,TResult? Function( String scheduleId,  PlatformInt64 revision,  String occurrenceId,  String title)?  scheduleConfirm,TResult? Function( String name,  PlatformInt64? expiresAt,  SecretCondition state)?  secretExpiring,TResult? Function( AttentionAccount account)?  accountSignIn,TResult? Function( AttentionAccount account,  String window,  double usedPercent,  PlatformInt64? resetsAt)?  quotaLow,TResult? Function( AttentionAccount account,  String benefitId,  PlatformInt64 expiresAt)?  resetExpiring,TResult? Function( String profile,  BigInt session,  int tab,  String? url,  String reason)?  browserTakeover,}) {final _that = this;
switch (_that) {
case AttentionKind_BotAsk() when botAsk != null:
return botAsk(_that.askId,_that.runId,_that.botName,_that.action,_that.command,_that.scope,_that.commandTruncated);case AttentionKind_Question() when question != null:
return question(_that.questionId,_that.prompts,_that.handoff);case AttentionKind_FailedRun() when failedRun != null:
return failedRun(_that.runId,_that.title,_that.message,_that.settledAt);case AttentionKind_Changes() when changes != null:
return changes(_that.botId,_that.projectId,_that.revision,_that.files,_that.added,_that.removed,_that.branch,_that.scanFault);case AttentionKind_ConnectorDown() when connectorDown != null:
return connectorDown(_that.connectionId,_that.service,_that.status,_that.explanation);case AttentionKind_ScheduleBlocked() when scheduleBlocked != null:
return scheduleBlocked(_that.scheduleId,_that.revision,_that.title,_that.reason);case AttentionKind_ScheduleConfirm() when scheduleConfirm != null:
return scheduleConfirm(_that.scheduleId,_that.revision,_that.occurrenceId,_that.title);case AttentionKind_SecretExpiring() when secretExpiring != null:
return secretExpiring(_that.name,_that.expiresAt,_that.state);case AttentionKind_AccountSignIn() when accountSignIn != null:
return accountSignIn(_that.account);case AttentionKind_QuotaLow() when quotaLow != null:
return quotaLow(_that.account,_that.window,_that.usedPercent,_that.resetsAt);case AttentionKind_ResetExpiring() when resetExpiring != null:
return resetExpiring(_that.account,_that.benefitId,_that.expiresAt);case AttentionKind_BrowserTakeover() when browserTakeover != null:
return browserTakeover(_that.profile,_that.session,_that.tab,_that.url,_that.reason);case _:
  return null;

}
}

}

/// @nodoc


class AttentionKind_BotAsk extends AttentionKind {
  const AttentionKind_BotAsk({required this.askId, required this.runId, required this.botName, required this.action, this.command, required this.scope, required this.commandTruncated}): super._();
  

 final  String askId;
 final  String runId;
 final  String botName;
 final  String action;
 final  String? command;
 final  String scope;
 final  bool commandTruncated;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_BotAskCopyWith<AttentionKind_BotAsk> get copyWith => _$AttentionKind_BotAskCopyWithImpl<AttentionKind_BotAsk>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_BotAsk&&(identical(other.askId, askId) || other.askId == askId)&&(identical(other.runId, runId) || other.runId == runId)&&(identical(other.botName, botName) || other.botName == botName)&&(identical(other.action, action) || other.action == action)&&(identical(other.command, command) || other.command == command)&&(identical(other.scope, scope) || other.scope == scope)&&(identical(other.commandTruncated, commandTruncated) || other.commandTruncated == commandTruncated));
}


@override
int get hashCode => Object.hash(runtimeType,askId,runId,botName,action,command,scope,commandTruncated);

@override
String toString() {
  return 'AttentionKind.botAsk(askId: $askId, runId: $runId, botName: $botName, action: $action, command: $command, scope: $scope, commandTruncated: $commandTruncated)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_BotAskCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_BotAskCopyWith(AttentionKind_BotAsk value, $Res Function(AttentionKind_BotAsk) _then) = _$AttentionKind_BotAskCopyWithImpl;
@useResult
$Res call({
 String askId, String runId, String botName, String action, String? command, String scope, bool commandTruncated
});




}
/// @nodoc
class _$AttentionKind_BotAskCopyWithImpl<$Res>
    implements $AttentionKind_BotAskCopyWith<$Res> {
  _$AttentionKind_BotAskCopyWithImpl(this._self, this._then);

  final AttentionKind_BotAsk _self;
  final $Res Function(AttentionKind_BotAsk) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? askId = null,Object? runId = null,Object? botName = null,Object? action = null,Object? command = freezed,Object? scope = null,Object? commandTruncated = null,}) {
  return _then(AttentionKind_BotAsk(
askId: null == askId ? _self.askId : askId // ignore: cast_nullable_to_non_nullable
as String,runId: null == runId ? _self.runId : runId // ignore: cast_nullable_to_non_nullable
as String,botName: null == botName ? _self.botName : botName // ignore: cast_nullable_to_non_nullable
as String,action: null == action ? _self.action : action // ignore: cast_nullable_to_non_nullable
as String,command: freezed == command ? _self.command : command // ignore: cast_nullable_to_non_nullable
as String?,scope: null == scope ? _self.scope : scope // ignore: cast_nullable_to_non_nullable
as String,commandTruncated: null == commandTruncated ? _self.commandTruncated : commandTruncated // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class AttentionKind_Question extends AttentionKind {
  const AttentionKind_Question({required this.questionId, required final  List<QuestionPrompt> prompts, this.handoff}): _prompts = prompts,super._();
  

 final  String questionId;
 final  List<QuestionPrompt> _prompts;
 List<QuestionPrompt> get prompts {
  if (_prompts is EqualUnmodifiableListView) return _prompts;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_prompts);
}

 final  String? handoff;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_QuestionCopyWith<AttentionKind_Question> get copyWith => _$AttentionKind_QuestionCopyWithImpl<AttentionKind_Question>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_Question&&(identical(other.questionId, questionId) || other.questionId == questionId)&&const DeepCollectionEquality().equals(other._prompts, _prompts)&&(identical(other.handoff, handoff) || other.handoff == handoff));
}


@override
int get hashCode => Object.hash(runtimeType,questionId,const DeepCollectionEquality().hash(_prompts),handoff);

@override
String toString() {
  return 'AttentionKind.question(questionId: $questionId, prompts: $prompts, handoff: $handoff)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_QuestionCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_QuestionCopyWith(AttentionKind_Question value, $Res Function(AttentionKind_Question) _then) = _$AttentionKind_QuestionCopyWithImpl;
@useResult
$Res call({
 String questionId, List<QuestionPrompt> prompts, String? handoff
});




}
/// @nodoc
class _$AttentionKind_QuestionCopyWithImpl<$Res>
    implements $AttentionKind_QuestionCopyWith<$Res> {
  _$AttentionKind_QuestionCopyWithImpl(this._self, this._then);

  final AttentionKind_Question _self;
  final $Res Function(AttentionKind_Question) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? questionId = null,Object? prompts = null,Object? handoff = freezed,}) {
  return _then(AttentionKind_Question(
questionId: null == questionId ? _self.questionId : questionId // ignore: cast_nullable_to_non_nullable
as String,prompts: null == prompts ? _self._prompts : prompts // ignore: cast_nullable_to_non_nullable
as List<QuestionPrompt>,handoff: freezed == handoff ? _self.handoff : handoff // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class AttentionKind_FailedRun extends AttentionKind {
  const AttentionKind_FailedRun({required this.runId, required this.title, required this.message, required this.settledAt}): super._();
  

 final  String runId;
 final  String title;
 final  String message;
 final  PlatformInt64 settledAt;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_FailedRunCopyWith<AttentionKind_FailedRun> get copyWith => _$AttentionKind_FailedRunCopyWithImpl<AttentionKind_FailedRun>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_FailedRun&&(identical(other.runId, runId) || other.runId == runId)&&(identical(other.title, title) || other.title == title)&&(identical(other.message, message) || other.message == message)&&(identical(other.settledAt, settledAt) || other.settledAt == settledAt));
}


@override
int get hashCode => Object.hash(runtimeType,runId,title,message,settledAt);

@override
String toString() {
  return 'AttentionKind.failedRun(runId: $runId, title: $title, message: $message, settledAt: $settledAt)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_FailedRunCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_FailedRunCopyWith(AttentionKind_FailedRun value, $Res Function(AttentionKind_FailedRun) _then) = _$AttentionKind_FailedRunCopyWithImpl;
@useResult
$Res call({
 String runId, String title, String message, PlatformInt64 settledAt
});




}
/// @nodoc
class _$AttentionKind_FailedRunCopyWithImpl<$Res>
    implements $AttentionKind_FailedRunCopyWith<$Res> {
  _$AttentionKind_FailedRunCopyWithImpl(this._self, this._then);

  final AttentionKind_FailedRun _self;
  final $Res Function(AttentionKind_FailedRun) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? runId = null,Object? title = null,Object? message = null,Object? settledAt = null,}) {
  return _then(AttentionKind_FailedRun(
runId: null == runId ? _self.runId : runId // ignore: cast_nullable_to_non_nullable
as String,title: null == title ? _self.title : title // ignore: cast_nullable_to_non_nullable
as String,message: null == message ? _self.message : message // ignore: cast_nullable_to_non_nullable
as String,settledAt: null == settledAt ? _self.settledAt : settledAt // ignore: cast_nullable_to_non_nullable
as PlatformInt64,
  ));
}


}

/// @nodoc


class AttentionKind_Changes extends AttentionKind {
  const AttentionKind_Changes({required this.botId, required this.projectId, required this.revision, required this.files, required this.added, required this.removed, this.branch, this.scanFault}): super._();
  

 final  String botId;
 final  String projectId;
 final  String revision;
 final  int files;
 final  int added;
 final  int removed;
 final  String? branch;
 final  String? scanFault;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_ChangesCopyWith<AttentionKind_Changes> get copyWith => _$AttentionKind_ChangesCopyWithImpl<AttentionKind_Changes>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_Changes&&(identical(other.botId, botId) || other.botId == botId)&&(identical(other.projectId, projectId) || other.projectId == projectId)&&(identical(other.revision, revision) || other.revision == revision)&&(identical(other.files, files) || other.files == files)&&(identical(other.added, added) || other.added == added)&&(identical(other.removed, removed) || other.removed == removed)&&(identical(other.branch, branch) || other.branch == branch)&&(identical(other.scanFault, scanFault) || other.scanFault == scanFault));
}


@override
int get hashCode => Object.hash(runtimeType,botId,projectId,revision,files,added,removed,branch,scanFault);

@override
String toString() {
  return 'AttentionKind.changes(botId: $botId, projectId: $projectId, revision: $revision, files: $files, added: $added, removed: $removed, branch: $branch, scanFault: $scanFault)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_ChangesCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_ChangesCopyWith(AttentionKind_Changes value, $Res Function(AttentionKind_Changes) _then) = _$AttentionKind_ChangesCopyWithImpl;
@useResult
$Res call({
 String botId, String projectId, String revision, int files, int added, int removed, String? branch, String? scanFault
});




}
/// @nodoc
class _$AttentionKind_ChangesCopyWithImpl<$Res>
    implements $AttentionKind_ChangesCopyWith<$Res> {
  _$AttentionKind_ChangesCopyWithImpl(this._self, this._then);

  final AttentionKind_Changes _self;
  final $Res Function(AttentionKind_Changes) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? botId = null,Object? projectId = null,Object? revision = null,Object? files = null,Object? added = null,Object? removed = null,Object? branch = freezed,Object? scanFault = freezed,}) {
  return _then(AttentionKind_Changes(
botId: null == botId ? _self.botId : botId // ignore: cast_nullable_to_non_nullable
as String,projectId: null == projectId ? _self.projectId : projectId // ignore: cast_nullable_to_non_nullable
as String,revision: null == revision ? _self.revision : revision // ignore: cast_nullable_to_non_nullable
as String,files: null == files ? _self.files : files // ignore: cast_nullable_to_non_nullable
as int,added: null == added ? _self.added : added // ignore: cast_nullable_to_non_nullable
as int,removed: null == removed ? _self.removed : removed // ignore: cast_nullable_to_non_nullable
as int,branch: freezed == branch ? _self.branch : branch // ignore: cast_nullable_to_non_nullable
as String?,scanFault: freezed == scanFault ? _self.scanFault : scanFault // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class AttentionKind_ConnectorDown extends AttentionKind {
  const AttentionKind_ConnectorDown({required this.connectionId, required this.service, required this.status, required this.explanation}): super._();
  

 final  String connectionId;
/// The connection's service, such as "Telegram"; empty when it cannot be read.
 final  String service;
/// Plain label such as "Reconnect required".
 final  String status;
 final  String explanation;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_ConnectorDownCopyWith<AttentionKind_ConnectorDown> get copyWith => _$AttentionKind_ConnectorDownCopyWithImpl<AttentionKind_ConnectorDown>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_ConnectorDown&&(identical(other.connectionId, connectionId) || other.connectionId == connectionId)&&(identical(other.service, service) || other.service == service)&&(identical(other.status, status) || other.status == status)&&(identical(other.explanation, explanation) || other.explanation == explanation));
}


@override
int get hashCode => Object.hash(runtimeType,connectionId,service,status,explanation);

@override
String toString() {
  return 'AttentionKind.connectorDown(connectionId: $connectionId, service: $service, status: $status, explanation: $explanation)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_ConnectorDownCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_ConnectorDownCopyWith(AttentionKind_ConnectorDown value, $Res Function(AttentionKind_ConnectorDown) _then) = _$AttentionKind_ConnectorDownCopyWithImpl;
@useResult
$Res call({
 String connectionId, String service, String status, String explanation
});




}
/// @nodoc
class _$AttentionKind_ConnectorDownCopyWithImpl<$Res>
    implements $AttentionKind_ConnectorDownCopyWith<$Res> {
  _$AttentionKind_ConnectorDownCopyWithImpl(this._self, this._then);

  final AttentionKind_ConnectorDown _self;
  final $Res Function(AttentionKind_ConnectorDown) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? connectionId = null,Object? service = null,Object? status = null,Object? explanation = null,}) {
  return _then(AttentionKind_ConnectorDown(
connectionId: null == connectionId ? _self.connectionId : connectionId // ignore: cast_nullable_to_non_nullable
as String,service: null == service ? _self.service : service // ignore: cast_nullable_to_non_nullable
as String,status: null == status ? _self.status : status // ignore: cast_nullable_to_non_nullable
as String,explanation: null == explanation ? _self.explanation : explanation // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class AttentionKind_ScheduleBlocked extends AttentionKind {
  const AttentionKind_ScheduleBlocked({required this.scheduleId, required this.revision, required this.title, required this.reason}): super._();
  

 final  String scheduleId;
 final  PlatformInt64 revision;
 final  String title;
 final  String reason;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_ScheduleBlockedCopyWith<AttentionKind_ScheduleBlocked> get copyWith => _$AttentionKind_ScheduleBlockedCopyWithImpl<AttentionKind_ScheduleBlocked>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_ScheduleBlocked&&(identical(other.scheduleId, scheduleId) || other.scheduleId == scheduleId)&&(identical(other.revision, revision) || other.revision == revision)&&(identical(other.title, title) || other.title == title)&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,scheduleId,revision,title,reason);

@override
String toString() {
  return 'AttentionKind.scheduleBlocked(scheduleId: $scheduleId, revision: $revision, title: $title, reason: $reason)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_ScheduleBlockedCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_ScheduleBlockedCopyWith(AttentionKind_ScheduleBlocked value, $Res Function(AttentionKind_ScheduleBlocked) _then) = _$AttentionKind_ScheduleBlockedCopyWithImpl;
@useResult
$Res call({
 String scheduleId, PlatformInt64 revision, String title, String reason
});




}
/// @nodoc
class _$AttentionKind_ScheduleBlockedCopyWithImpl<$Res>
    implements $AttentionKind_ScheduleBlockedCopyWith<$Res> {
  _$AttentionKind_ScheduleBlockedCopyWithImpl(this._self, this._then);

  final AttentionKind_ScheduleBlocked _self;
  final $Res Function(AttentionKind_ScheduleBlocked) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? scheduleId = null,Object? revision = null,Object? title = null,Object? reason = null,}) {
  return _then(AttentionKind_ScheduleBlocked(
scheduleId: null == scheduleId ? _self.scheduleId : scheduleId // ignore: cast_nullable_to_non_nullable
as String,revision: null == revision ? _self.revision : revision // ignore: cast_nullable_to_non_nullable
as PlatformInt64,title: null == title ? _self.title : title // ignore: cast_nullable_to_non_nullable
as String,reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class AttentionKind_ScheduleConfirm extends AttentionKind {
  const AttentionKind_ScheduleConfirm({required this.scheduleId, required this.revision, required this.occurrenceId, required this.title}): super._();
  

 final  String scheduleId;
 final  PlatformInt64 revision;
 final  String occurrenceId;
 final  String title;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_ScheduleConfirmCopyWith<AttentionKind_ScheduleConfirm> get copyWith => _$AttentionKind_ScheduleConfirmCopyWithImpl<AttentionKind_ScheduleConfirm>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_ScheduleConfirm&&(identical(other.scheduleId, scheduleId) || other.scheduleId == scheduleId)&&(identical(other.revision, revision) || other.revision == revision)&&(identical(other.occurrenceId, occurrenceId) || other.occurrenceId == occurrenceId)&&(identical(other.title, title) || other.title == title));
}


@override
int get hashCode => Object.hash(runtimeType,scheduleId,revision,occurrenceId,title);

@override
String toString() {
  return 'AttentionKind.scheduleConfirm(scheduleId: $scheduleId, revision: $revision, occurrenceId: $occurrenceId, title: $title)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_ScheduleConfirmCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_ScheduleConfirmCopyWith(AttentionKind_ScheduleConfirm value, $Res Function(AttentionKind_ScheduleConfirm) _then) = _$AttentionKind_ScheduleConfirmCopyWithImpl;
@useResult
$Res call({
 String scheduleId, PlatformInt64 revision, String occurrenceId, String title
});




}
/// @nodoc
class _$AttentionKind_ScheduleConfirmCopyWithImpl<$Res>
    implements $AttentionKind_ScheduleConfirmCopyWith<$Res> {
  _$AttentionKind_ScheduleConfirmCopyWithImpl(this._self, this._then);

  final AttentionKind_ScheduleConfirm _self;
  final $Res Function(AttentionKind_ScheduleConfirm) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? scheduleId = null,Object? revision = null,Object? occurrenceId = null,Object? title = null,}) {
  return _then(AttentionKind_ScheduleConfirm(
scheduleId: null == scheduleId ? _self.scheduleId : scheduleId // ignore: cast_nullable_to_non_nullable
as String,revision: null == revision ? _self.revision : revision // ignore: cast_nullable_to_non_nullable
as PlatformInt64,occurrenceId: null == occurrenceId ? _self.occurrenceId : occurrenceId // ignore: cast_nullable_to_non_nullable
as String,title: null == title ? _self.title : title // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class AttentionKind_SecretExpiring extends AttentionKind {
  const AttentionKind_SecretExpiring({required this.name, this.expiresAt, required this.state}): super._();
  

 final  String name;
 final  PlatformInt64? expiresAt;
 final  SecretCondition state;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_SecretExpiringCopyWith<AttentionKind_SecretExpiring> get copyWith => _$AttentionKind_SecretExpiringCopyWithImpl<AttentionKind_SecretExpiring>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_SecretExpiring&&(identical(other.name, name) || other.name == name)&&(identical(other.expiresAt, expiresAt) || other.expiresAt == expiresAt)&&(identical(other.state, state) || other.state == state));
}


@override
int get hashCode => Object.hash(runtimeType,name,expiresAt,state);

@override
String toString() {
  return 'AttentionKind.secretExpiring(name: $name, expiresAt: $expiresAt, state: $state)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_SecretExpiringCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_SecretExpiringCopyWith(AttentionKind_SecretExpiring value, $Res Function(AttentionKind_SecretExpiring) _then) = _$AttentionKind_SecretExpiringCopyWithImpl;
@useResult
$Res call({
 String name, PlatformInt64? expiresAt, SecretCondition state
});




}
/// @nodoc
class _$AttentionKind_SecretExpiringCopyWithImpl<$Res>
    implements $AttentionKind_SecretExpiringCopyWith<$Res> {
  _$AttentionKind_SecretExpiringCopyWithImpl(this._self, this._then);

  final AttentionKind_SecretExpiring _self;
  final $Res Function(AttentionKind_SecretExpiring) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? name = null,Object? expiresAt = freezed,Object? state = null,}) {
  return _then(AttentionKind_SecretExpiring(
name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,expiresAt: freezed == expiresAt ? _self.expiresAt : expiresAt // ignore: cast_nullable_to_non_nullable
as PlatformInt64?,state: null == state ? _self.state : state // ignore: cast_nullable_to_non_nullable
as SecretCondition,
  ));
}


}

/// @nodoc


class AttentionKind_AccountSignIn extends AttentionKind {
  const AttentionKind_AccountSignIn({required this.account}): super._();
  

 final  AttentionAccount account;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_AccountSignInCopyWith<AttentionKind_AccountSignIn> get copyWith => _$AttentionKind_AccountSignInCopyWithImpl<AttentionKind_AccountSignIn>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_AccountSignIn&&(identical(other.account, account) || other.account == account));
}


@override
int get hashCode => Object.hash(runtimeType,account);

@override
String toString() {
  return 'AttentionKind.accountSignIn(account: $account)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_AccountSignInCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_AccountSignInCopyWith(AttentionKind_AccountSignIn value, $Res Function(AttentionKind_AccountSignIn) _then) = _$AttentionKind_AccountSignInCopyWithImpl;
@useResult
$Res call({
 AttentionAccount account
});




}
/// @nodoc
class _$AttentionKind_AccountSignInCopyWithImpl<$Res>
    implements $AttentionKind_AccountSignInCopyWith<$Res> {
  _$AttentionKind_AccountSignInCopyWithImpl(this._self, this._then);

  final AttentionKind_AccountSignIn _self;
  final $Res Function(AttentionKind_AccountSignIn) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? account = null,}) {
  return _then(AttentionKind_AccountSignIn(
account: null == account ? _self.account : account // ignore: cast_nullable_to_non_nullable
as AttentionAccount,
  ));
}


}

/// @nodoc


class AttentionKind_QuotaLow extends AttentionKind {
  const AttentionKind_QuotaLow({required this.account, required this.window, required this.usedPercent, this.resetsAt}): super._();
  

 final  AttentionAccount account;
 final  String window;
 final  double usedPercent;
 final  PlatformInt64? resetsAt;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_QuotaLowCopyWith<AttentionKind_QuotaLow> get copyWith => _$AttentionKind_QuotaLowCopyWithImpl<AttentionKind_QuotaLow>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_QuotaLow&&(identical(other.account, account) || other.account == account)&&(identical(other.window, window) || other.window == window)&&(identical(other.usedPercent, usedPercent) || other.usedPercent == usedPercent)&&(identical(other.resetsAt, resetsAt) || other.resetsAt == resetsAt));
}


@override
int get hashCode => Object.hash(runtimeType,account,window,usedPercent,resetsAt);

@override
String toString() {
  return 'AttentionKind.quotaLow(account: $account, window: $window, usedPercent: $usedPercent, resetsAt: $resetsAt)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_QuotaLowCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_QuotaLowCopyWith(AttentionKind_QuotaLow value, $Res Function(AttentionKind_QuotaLow) _then) = _$AttentionKind_QuotaLowCopyWithImpl;
@useResult
$Res call({
 AttentionAccount account, String window, double usedPercent, PlatformInt64? resetsAt
});




}
/// @nodoc
class _$AttentionKind_QuotaLowCopyWithImpl<$Res>
    implements $AttentionKind_QuotaLowCopyWith<$Res> {
  _$AttentionKind_QuotaLowCopyWithImpl(this._self, this._then);

  final AttentionKind_QuotaLow _self;
  final $Res Function(AttentionKind_QuotaLow) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? account = null,Object? window = null,Object? usedPercent = null,Object? resetsAt = freezed,}) {
  return _then(AttentionKind_QuotaLow(
account: null == account ? _self.account : account // ignore: cast_nullable_to_non_nullable
as AttentionAccount,window: null == window ? _self.window : window // ignore: cast_nullable_to_non_nullable
as String,usedPercent: null == usedPercent ? _self.usedPercent : usedPercent // ignore: cast_nullable_to_non_nullable
as double,resetsAt: freezed == resetsAt ? _self.resetsAt : resetsAt // ignore: cast_nullable_to_non_nullable
as PlatformInt64?,
  ));
}


}

/// @nodoc


class AttentionKind_ResetExpiring extends AttentionKind {
  const AttentionKind_ResetExpiring({required this.account, required this.benefitId, required this.expiresAt}): super._();
  

 final  AttentionAccount account;
 final  String benefitId;
 final  PlatformInt64 expiresAt;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_ResetExpiringCopyWith<AttentionKind_ResetExpiring> get copyWith => _$AttentionKind_ResetExpiringCopyWithImpl<AttentionKind_ResetExpiring>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_ResetExpiring&&(identical(other.account, account) || other.account == account)&&(identical(other.benefitId, benefitId) || other.benefitId == benefitId)&&(identical(other.expiresAt, expiresAt) || other.expiresAt == expiresAt));
}


@override
int get hashCode => Object.hash(runtimeType,account,benefitId,expiresAt);

@override
String toString() {
  return 'AttentionKind.resetExpiring(account: $account, benefitId: $benefitId, expiresAt: $expiresAt)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_ResetExpiringCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_ResetExpiringCopyWith(AttentionKind_ResetExpiring value, $Res Function(AttentionKind_ResetExpiring) _then) = _$AttentionKind_ResetExpiringCopyWithImpl;
@useResult
$Res call({
 AttentionAccount account, String benefitId, PlatformInt64 expiresAt
});




}
/// @nodoc
class _$AttentionKind_ResetExpiringCopyWithImpl<$Res>
    implements $AttentionKind_ResetExpiringCopyWith<$Res> {
  _$AttentionKind_ResetExpiringCopyWithImpl(this._self, this._then);

  final AttentionKind_ResetExpiring _self;
  final $Res Function(AttentionKind_ResetExpiring) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? account = null,Object? benefitId = null,Object? expiresAt = null,}) {
  return _then(AttentionKind_ResetExpiring(
account: null == account ? _self.account : account // ignore: cast_nullable_to_non_nullable
as AttentionAccount,benefitId: null == benefitId ? _self.benefitId : benefitId // ignore: cast_nullable_to_non_nullable
as String,expiresAt: null == expiresAt ? _self.expiresAt : expiresAt // ignore: cast_nullable_to_non_nullable
as PlatformInt64,
  ));
}


}

/// @nodoc


class AttentionKind_BrowserTakeover extends AttentionKind {
  const AttentionKind_BrowserTakeover({required this.profile, required this.session, required this.tab, this.url, required this.reason}): super._();
  

 final  String profile;
 final  BigInt session;
 final  int tab;
 final  String? url;
 final  String reason;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$AttentionKind_BrowserTakeoverCopyWith<AttentionKind_BrowserTakeover> get copyWith => _$AttentionKind_BrowserTakeoverCopyWithImpl<AttentionKind_BrowserTakeover>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is AttentionKind_BrowserTakeover&&(identical(other.profile, profile) || other.profile == profile)&&(identical(other.session, session) || other.session == session)&&(identical(other.tab, tab) || other.tab == tab)&&(identical(other.url, url) || other.url == url)&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,profile,session,tab,url,reason);

@override
String toString() {
  return 'AttentionKind.browserTakeover(profile: $profile, session: $session, tab: $tab, url: $url, reason: $reason)';
}


}

/// @nodoc
abstract mixin class $AttentionKind_BrowserTakeoverCopyWith<$Res> implements $AttentionKindCopyWith<$Res> {
  factory $AttentionKind_BrowserTakeoverCopyWith(AttentionKind_BrowserTakeover value, $Res Function(AttentionKind_BrowserTakeover) _then) = _$AttentionKind_BrowserTakeoverCopyWithImpl;
@useResult
$Res call({
 String profile, BigInt session, int tab, String? url, String reason
});




}
/// @nodoc
class _$AttentionKind_BrowserTakeoverCopyWithImpl<$Res>
    implements $AttentionKind_BrowserTakeoverCopyWith<$Res> {
  _$AttentionKind_BrowserTakeoverCopyWithImpl(this._self, this._then);

  final AttentionKind_BrowserTakeover _self;
  final $Res Function(AttentionKind_BrowserTakeover) _then;

/// Create a copy of AttentionKind
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? profile = null,Object? session = null,Object? tab = null,Object? url = freezed,Object? reason = null,}) {
  return _then(AttentionKind_BrowserTakeover(
profile: null == profile ? _self.profile : profile // ignore: cast_nullable_to_non_nullable
as String,session: null == session ? _self.session : session // ignore: cast_nullable_to_non_nullable
as BigInt,tab: null == tab ? _self.tab : tab // ignore: cast_nullable_to_non_nullable
as int,url: freezed == url ? _self.url : url // ignore: cast_nullable_to_non_nullable
as String?,reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$BotEngine {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotEngine);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'BotEngine()';
}


}

/// @nodoc
class $BotEngineCopyWith<$Res>  {
$BotEngineCopyWith(BotEngine _, $Res Function(BotEngine) __);
}


/// Adds pattern-matching-related methods to [BotEngine].
extension BotEnginePatterns on BotEngine {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( BotEngine_Host value)?  host,TResult Function( BotEngine_Sandbox value)?  sandbox,TResult Function( BotEngine_Container value)?  container,TResult Function( BotEngine_VirtualMachine value)?  virtualMachine,TResult Function( BotEngine_Remote value)?  remote,required TResult orElse(),}){
final _that = this;
switch (_that) {
case BotEngine_Host() when host != null:
return host(_that);case BotEngine_Sandbox() when sandbox != null:
return sandbox(_that);case BotEngine_Container() when container != null:
return container(_that);case BotEngine_VirtualMachine() when virtualMachine != null:
return virtualMachine(_that);case BotEngine_Remote() when remote != null:
return remote(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( BotEngine_Host value)  host,required TResult Function( BotEngine_Sandbox value)  sandbox,required TResult Function( BotEngine_Container value)  container,required TResult Function( BotEngine_VirtualMachine value)  virtualMachine,required TResult Function( BotEngine_Remote value)  remote,}){
final _that = this;
switch (_that) {
case BotEngine_Host():
return host(_that);case BotEngine_Sandbox():
return sandbox(_that);case BotEngine_Container():
return container(_that);case BotEngine_VirtualMachine():
return virtualMachine(_that);case BotEngine_Remote():
return remote(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( BotEngine_Host value)?  host,TResult? Function( BotEngine_Sandbox value)?  sandbox,TResult? Function( BotEngine_Container value)?  container,TResult? Function( BotEngine_VirtualMachine value)?  virtualMachine,TResult? Function( BotEngine_Remote value)?  remote,}){
final _that = this;
switch (_that) {
case BotEngine_Host() when host != null:
return host(_that);case BotEngine_Sandbox() when sandbox != null:
return sandbox(_that);case BotEngine_Container() when container != null:
return container(_that);case BotEngine_VirtualMachine() when virtualMachine != null:
return virtualMachine(_that);case BotEngine_Remote() when remote != null:
return remote(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  host,TResult Function( bool network)?  sandbox,TResult Function( String image,  bool network,  bool desktop)?  container,TResult Function( BotVmImage image,  int cpus,  int memoryMb)?  virtualMachine,TResult Function( String host,  int port,  String user,  String keySecret)?  remote,required TResult orElse(),}) {final _that = this;
switch (_that) {
case BotEngine_Host() when host != null:
return host();case BotEngine_Sandbox() when sandbox != null:
return sandbox(_that.network);case BotEngine_Container() when container != null:
return container(_that.image,_that.network,_that.desktop);case BotEngine_VirtualMachine() when virtualMachine != null:
return virtualMachine(_that.image,_that.cpus,_that.memoryMb);case BotEngine_Remote() when remote != null:
return remote(_that.host,_that.port,_that.user,_that.keySecret);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  host,required TResult Function( bool network)  sandbox,required TResult Function( String image,  bool network,  bool desktop)  container,required TResult Function( BotVmImage image,  int cpus,  int memoryMb)  virtualMachine,required TResult Function( String host,  int port,  String user,  String keySecret)  remote,}) {final _that = this;
switch (_that) {
case BotEngine_Host():
return host();case BotEngine_Sandbox():
return sandbox(_that.network);case BotEngine_Container():
return container(_that.image,_that.network,_that.desktop);case BotEngine_VirtualMachine():
return virtualMachine(_that.image,_that.cpus,_that.memoryMb);case BotEngine_Remote():
return remote(_that.host,_that.port,_that.user,_that.keySecret);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  host,TResult? Function( bool network)?  sandbox,TResult? Function( String image,  bool network,  bool desktop)?  container,TResult? Function( BotVmImage image,  int cpus,  int memoryMb)?  virtualMachine,TResult? Function( String host,  int port,  String user,  String keySecret)?  remote,}) {final _that = this;
switch (_that) {
case BotEngine_Host() when host != null:
return host();case BotEngine_Sandbox() when sandbox != null:
return sandbox(_that.network);case BotEngine_Container() when container != null:
return container(_that.image,_that.network,_that.desktop);case BotEngine_VirtualMachine() when virtualMachine != null:
return virtualMachine(_that.image,_that.cpus,_that.memoryMb);case BotEngine_Remote() when remote != null:
return remote(_that.host,_that.port,_that.user,_that.keySecret);case _:
  return null;

}
}

}

/// @nodoc


class BotEngine_Host extends BotEngine {
  const BotEngine_Host(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotEngine_Host);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'BotEngine.host()';
}


}




/// @nodoc


class BotEngine_Sandbox extends BotEngine {
  const BotEngine_Sandbox({required this.network}): super._();
  

 final  bool network;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$BotEngine_SandboxCopyWith<BotEngine_Sandbox> get copyWith => _$BotEngine_SandboxCopyWithImpl<BotEngine_Sandbox>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotEngine_Sandbox&&(identical(other.network, network) || other.network == network));
}


@override
int get hashCode => Object.hash(runtimeType,network);

@override
String toString() {
  return 'BotEngine.sandbox(network: $network)';
}


}

/// @nodoc
abstract mixin class $BotEngine_SandboxCopyWith<$Res> implements $BotEngineCopyWith<$Res> {
  factory $BotEngine_SandboxCopyWith(BotEngine_Sandbox value, $Res Function(BotEngine_Sandbox) _then) = _$BotEngine_SandboxCopyWithImpl;
@useResult
$Res call({
 bool network
});




}
/// @nodoc
class _$BotEngine_SandboxCopyWithImpl<$Res>
    implements $BotEngine_SandboxCopyWith<$Res> {
  _$BotEngine_SandboxCopyWithImpl(this._self, this._then);

  final BotEngine_Sandbox _self;
  final $Res Function(BotEngine_Sandbox) _then;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? network = null,}) {
  return _then(BotEngine_Sandbox(
network: null == network ? _self.network : network // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class BotEngine_Container extends BotEngine {
  const BotEngine_Container({required this.image, required this.network, required this.desktop}): super._();
  

 final  String image;
 final  bool network;
/// A desktop starts when needed and stops when idle.
 final  bool desktop;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$BotEngine_ContainerCopyWith<BotEngine_Container> get copyWith => _$BotEngine_ContainerCopyWithImpl<BotEngine_Container>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotEngine_Container&&(identical(other.image, image) || other.image == image)&&(identical(other.network, network) || other.network == network)&&(identical(other.desktop, desktop) || other.desktop == desktop));
}


@override
int get hashCode => Object.hash(runtimeType,image,network,desktop);

@override
String toString() {
  return 'BotEngine.container(image: $image, network: $network, desktop: $desktop)';
}


}

/// @nodoc
abstract mixin class $BotEngine_ContainerCopyWith<$Res> implements $BotEngineCopyWith<$Res> {
  factory $BotEngine_ContainerCopyWith(BotEngine_Container value, $Res Function(BotEngine_Container) _then) = _$BotEngine_ContainerCopyWithImpl;
@useResult
$Res call({
 String image, bool network, bool desktop
});




}
/// @nodoc
class _$BotEngine_ContainerCopyWithImpl<$Res>
    implements $BotEngine_ContainerCopyWith<$Res> {
  _$BotEngine_ContainerCopyWithImpl(this._self, this._then);

  final BotEngine_Container _self;
  final $Res Function(BotEngine_Container) _then;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? image = null,Object? network = null,Object? desktop = null,}) {
  return _then(BotEngine_Container(
image: null == image ? _self.image : image // ignore: cast_nullable_to_non_nullable
as String,network: null == network ? _self.network : network // ignore: cast_nullable_to_non_nullable
as bool,desktop: null == desktop ? _self.desktop : desktop // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class BotEngine_VirtualMachine extends BotEngine {
  const BotEngine_VirtualMachine({required this.image, required this.cpus, required this.memoryMb}): super._();
  

 final  BotVmImage image;
 final  int cpus;
 final  int memoryMb;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$BotEngine_VirtualMachineCopyWith<BotEngine_VirtualMachine> get copyWith => _$BotEngine_VirtualMachineCopyWithImpl<BotEngine_VirtualMachine>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotEngine_VirtualMachine&&(identical(other.image, image) || other.image == image)&&(identical(other.cpus, cpus) || other.cpus == cpus)&&(identical(other.memoryMb, memoryMb) || other.memoryMb == memoryMb));
}


@override
int get hashCode => Object.hash(runtimeType,image,cpus,memoryMb);

@override
String toString() {
  return 'BotEngine.virtualMachine(image: $image, cpus: $cpus, memoryMb: $memoryMb)';
}


}

/// @nodoc
abstract mixin class $BotEngine_VirtualMachineCopyWith<$Res> implements $BotEngineCopyWith<$Res> {
  factory $BotEngine_VirtualMachineCopyWith(BotEngine_VirtualMachine value, $Res Function(BotEngine_VirtualMachine) _then) = _$BotEngine_VirtualMachineCopyWithImpl;
@useResult
$Res call({
 BotVmImage image, int cpus, int memoryMb
});


$BotVmImageCopyWith<$Res> get image;

}
/// @nodoc
class _$BotEngine_VirtualMachineCopyWithImpl<$Res>
    implements $BotEngine_VirtualMachineCopyWith<$Res> {
  _$BotEngine_VirtualMachineCopyWithImpl(this._self, this._then);

  final BotEngine_VirtualMachine _self;
  final $Res Function(BotEngine_VirtualMachine) _then;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? image = null,Object? cpus = null,Object? memoryMb = null,}) {
  return _then(BotEngine_VirtualMachine(
image: null == image ? _self.image : image // ignore: cast_nullable_to_non_nullable
as BotVmImage,cpus: null == cpus ? _self.cpus : cpus // ignore: cast_nullable_to_non_nullable
as int,memoryMb: null == memoryMb ? _self.memoryMb : memoryMb // ignore: cast_nullable_to_non_nullable
as int,
  ));
}

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@override
@pragma('vm:prefer-inline')
$BotVmImageCopyWith<$Res> get image {
  
  return $BotVmImageCopyWith<$Res>(_self.image, (value) {
    return _then(_self.copyWith(image: value));
  });
}
}

/// @nodoc


class BotEngine_Remote extends BotEngine {
  const BotEngine_Remote({required this.host, required this.port, required this.user, required this.keySecret}): super._();
  

 final  String host;
 final  int port;
 final  String user;
/// The saved secret holding the ssh key, by name.
 final  String keySecret;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$BotEngine_RemoteCopyWith<BotEngine_Remote> get copyWith => _$BotEngine_RemoteCopyWithImpl<BotEngine_Remote>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotEngine_Remote&&(identical(other.host, host) || other.host == host)&&(identical(other.port, port) || other.port == port)&&(identical(other.user, user) || other.user == user)&&(identical(other.keySecret, keySecret) || other.keySecret == keySecret));
}


@override
int get hashCode => Object.hash(runtimeType,host,port,user,keySecret);

@override
String toString() {
  return 'BotEngine.remote(host: $host, port: $port, user: $user, keySecret: $keySecret)';
}


}

/// @nodoc
abstract mixin class $BotEngine_RemoteCopyWith<$Res> implements $BotEngineCopyWith<$Res> {
  factory $BotEngine_RemoteCopyWith(BotEngine_Remote value, $Res Function(BotEngine_Remote) _then) = _$BotEngine_RemoteCopyWithImpl;
@useResult
$Res call({
 String host, int port, String user, String keySecret
});




}
/// @nodoc
class _$BotEngine_RemoteCopyWithImpl<$Res>
    implements $BotEngine_RemoteCopyWith<$Res> {
  _$BotEngine_RemoteCopyWithImpl(this._self, this._then);

  final BotEngine_Remote _self;
  final $Res Function(BotEngine_Remote) _then;

/// Create a copy of BotEngine
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? host = null,Object? port = null,Object? user = null,Object? keySecret = null,}) {
  return _then(BotEngine_Remote(
host: null == host ? _self.host : host // ignore: cast_nullable_to_non_nullable
as String,port: null == port ? _self.port : port // ignore: cast_nullable_to_non_nullable
as int,user: null == user ? _self.user : user // ignore: cast_nullable_to_non_nullable
as String,keySecret: null == keySecret ? _self.keySecret : keySecret // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$BotVmImage {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotVmImage);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'BotVmImage()';
}


}

/// @nodoc
class $BotVmImageCopyWith<$Res>  {
$BotVmImageCopyWith(BotVmImage _, $Res Function(BotVmImage) __);
}


/// Adds pattern-matching-related methods to [BotVmImage].
extension BotVmImagePatterns on BotVmImage {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( BotVmImage_Debian value)?  debian,TResult Function( BotVmImage_Arch value)?  arch,TResult Function( BotVmImage_File value)?  file,required TResult orElse(),}){
final _that = this;
switch (_that) {
case BotVmImage_Debian() when debian != null:
return debian(_that);case BotVmImage_Arch() when arch != null:
return arch(_that);case BotVmImage_File() when file != null:
return file(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( BotVmImage_Debian value)  debian,required TResult Function( BotVmImage_Arch value)  arch,required TResult Function( BotVmImage_File value)  file,}){
final _that = this;
switch (_that) {
case BotVmImage_Debian():
return debian(_that);case BotVmImage_Arch():
return arch(_that);case BotVmImage_File():
return file(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( BotVmImage_Debian value)?  debian,TResult? Function( BotVmImage_Arch value)?  arch,TResult? Function( BotVmImage_File value)?  file,}){
final _that = this;
switch (_that) {
case BotVmImage_Debian() when debian != null:
return debian(_that);case BotVmImage_Arch() when arch != null:
return arch(_that);case BotVmImage_File() when file != null:
return file(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  debian,TResult Function()?  arch,TResult Function( String path)?  file,required TResult orElse(),}) {final _that = this;
switch (_that) {
case BotVmImage_Debian() when debian != null:
return debian();case BotVmImage_Arch() when arch != null:
return arch();case BotVmImage_File() when file != null:
return file(_that.path);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  debian,required TResult Function()  arch,required TResult Function( String path)  file,}) {final _that = this;
switch (_that) {
case BotVmImage_Debian():
return debian();case BotVmImage_Arch():
return arch();case BotVmImage_File():
return file(_that.path);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  debian,TResult? Function()?  arch,TResult? Function( String path)?  file,}) {final _that = this;
switch (_that) {
case BotVmImage_Debian() when debian != null:
return debian();case BotVmImage_Arch() when arch != null:
return arch();case BotVmImage_File() when file != null:
return file(_that.path);case _:
  return null;

}
}

}

/// @nodoc


class BotVmImage_Debian extends BotVmImage {
  const BotVmImage_Debian(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotVmImage_Debian);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'BotVmImage.debian()';
}


}




/// @nodoc


class BotVmImage_Arch extends BotVmImage {
  const BotVmImage_Arch(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotVmImage_Arch);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'BotVmImage.arch()';
}


}




/// @nodoc


class BotVmImage_File extends BotVmImage {
  const BotVmImage_File({required this.path}): super._();
  

 final  String path;

/// Create a copy of BotVmImage
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$BotVmImage_FileCopyWith<BotVmImage_File> get copyWith => _$BotVmImage_FileCopyWithImpl<BotVmImage_File>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is BotVmImage_File&&(identical(other.path, path) || other.path == path));
}


@override
int get hashCode => Object.hash(runtimeType,path);

@override
String toString() {
  return 'BotVmImage.file(path: $path)';
}


}

/// @nodoc
abstract mixin class $BotVmImage_FileCopyWith<$Res> implements $BotVmImageCopyWith<$Res> {
  factory $BotVmImage_FileCopyWith(BotVmImage_File value, $Res Function(BotVmImage_File) _then) = _$BotVmImage_FileCopyWithImpl;
@useResult
$Res call({
 String path
});




}
/// @nodoc
class _$BotVmImage_FileCopyWithImpl<$Res>
    implements $BotVmImage_FileCopyWith<$Res> {
  _$BotVmImage_FileCopyWithImpl(this._self, this._then);

  final BotVmImage_File _self;
  final $Res Function(BotVmImage_File) _then;

/// Create a copy of BotVmImage
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? path = null,}) {
  return _then(BotVmImage_File(
path: null == path ? _self.path : path // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$ChatRow {

 String get id;
/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRowCopyWith<ChatRow> get copyWith => _$ChatRowCopyWithImpl<ChatRow>(this as ChatRow, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow&&(identical(other.id, id) || other.id == id));
}


@override
int get hashCode => Object.hash(runtimeType,id);

@override
String toString() {
  return 'ChatRow(id: $id)';
}


}

/// @nodoc
abstract mixin class $ChatRowCopyWith<$Res>  {
  factory $ChatRowCopyWith(ChatRow value, $Res Function(ChatRow) _then) = _$ChatRowCopyWithImpl;
@useResult
$Res call({
 String id
});




}
/// @nodoc
class _$ChatRowCopyWithImpl<$Res>
    implements $ChatRowCopyWith<$Res> {
  _$ChatRowCopyWithImpl(this._self, this._then);

  final ChatRow _self;
  final $Res Function(ChatRow) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') @override $Res call({Object? id = null,}) {
  return _then(_self.copyWith(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,
  ));
}

}


/// Adds pattern-matching-related methods to [ChatRow].
extension ChatRowPatterns on ChatRow {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( ChatRow_User value)?  user,TResult Function( ChatRow_Assistant value)?  assistant,TResult Function( ChatRow_Thinking value)?  thinking,TResult Function( ChatRow_ToolGroup value)?  toolGroup,TResult Function( ChatRow_Tool value)?  tool,TResult Function( ChatRow_Notice value)?  notice,TResult Function( ChatRow_UsageLimit value)?  usageLimit,TResult Function( ChatRow_Retry value)?  retry,TResult Function( ChatRow_Question value)?  question,required TResult orElse(),}){
final _that = this;
switch (_that) {
case ChatRow_User() when user != null:
return user(_that);case ChatRow_Assistant() when assistant != null:
return assistant(_that);case ChatRow_Thinking() when thinking != null:
return thinking(_that);case ChatRow_ToolGroup() when toolGroup != null:
return toolGroup(_that);case ChatRow_Tool() when tool != null:
return tool(_that);case ChatRow_Notice() when notice != null:
return notice(_that);case ChatRow_UsageLimit() when usageLimit != null:
return usageLimit(_that);case ChatRow_Retry() when retry != null:
return retry(_that);case ChatRow_Question() when question != null:
return question(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( ChatRow_User value)  user,required TResult Function( ChatRow_Assistant value)  assistant,required TResult Function( ChatRow_Thinking value)  thinking,required TResult Function( ChatRow_ToolGroup value)  toolGroup,required TResult Function( ChatRow_Tool value)  tool,required TResult Function( ChatRow_Notice value)  notice,required TResult Function( ChatRow_UsageLimit value)  usageLimit,required TResult Function( ChatRow_Retry value)  retry,required TResult Function( ChatRow_Question value)  question,}){
final _that = this;
switch (_that) {
case ChatRow_User():
return user(_that);case ChatRow_Assistant():
return assistant(_that);case ChatRow_Thinking():
return thinking(_that);case ChatRow_ToolGroup():
return toolGroup(_that);case ChatRow_Tool():
return tool(_that);case ChatRow_Notice():
return notice(_that);case ChatRow_UsageLimit():
return usageLimit(_that);case ChatRow_Retry():
return retry(_that);case ChatRow_Question():
return question(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( ChatRow_User value)?  user,TResult? Function( ChatRow_Assistant value)?  assistant,TResult? Function( ChatRow_Thinking value)?  thinking,TResult? Function( ChatRow_ToolGroup value)?  toolGroup,TResult? Function( ChatRow_Tool value)?  tool,TResult? Function( ChatRow_Notice value)?  notice,TResult? Function( ChatRow_UsageLimit value)?  usageLimit,TResult? Function( ChatRow_Retry value)?  retry,TResult? Function( ChatRow_Question value)?  question,}){
final _that = this;
switch (_that) {
case ChatRow_User() when user != null:
return user(_that);case ChatRow_Assistant() when assistant != null:
return assistant(_that);case ChatRow_Thinking() when thinking != null:
return thinking(_that);case ChatRow_ToolGroup() when toolGroup != null:
return toolGroup(_that);case ChatRow_Tool() when tool != null:
return tool(_that);case ChatRow_Notice() when notice != null:
return notice(_that);case ChatRow_UsageLimit() when usageLimit != null:
return usageLimit(_that);case ChatRow_Retry() when retry != null:
return retry(_that);case ChatRow_Question() when question != null:
return question(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String id,  String text,  List<AttachmentInfo> attachments,  bool steered,  String? botId)?  user,TResult Function( String id,  String text,  bool streaming,  bool finalAnswer)?  assistant,TResult Function( String id,  String text,  bool streaming)?  thinking,TResult Function( String id,  String summary,  PlatformInt64 failed,  PlatformInt64 count,  bool running)?  toolGroup,TResult Function( String id,  String title,  String? target,  ToolState state,  String details,  String? output,  List<DiffFile> files,  BigInt? durationMs,  bool inGroup,  bool? activityPinned,  bool scriptCall,  ToolScript? script,  PhoneToolPresentation? presentation,  String? plan,  AskedProjectCall? asked)?  tool,TResult Function( String id,  String text,  NoticeKind kind,  FailedRunNotice? failedRun,  List<String> names)?  notice,TResult Function( String id,  PhoneUsageLimit limit)?  usageLimit,TResult Function( String id,  int delayMs,  int attempt,  int max)?  retry,TResult Function( String id,  String questionId,  String runId,  List<QuestionPrompt> prompts,  PhoneQuestionStatus status,  List<String> answers)?  question,required TResult orElse(),}) {final _that = this;
switch (_that) {
case ChatRow_User() when user != null:
return user(_that.id,_that.text,_that.attachments,_that.steered,_that.botId);case ChatRow_Assistant() when assistant != null:
return assistant(_that.id,_that.text,_that.streaming,_that.finalAnswer);case ChatRow_Thinking() when thinking != null:
return thinking(_that.id,_that.text,_that.streaming);case ChatRow_ToolGroup() when toolGroup != null:
return toolGroup(_that.id,_that.summary,_that.failed,_that.count,_that.running);case ChatRow_Tool() when tool != null:
return tool(_that.id,_that.title,_that.target,_that.state,_that.details,_that.output,_that.files,_that.durationMs,_that.inGroup,_that.activityPinned,_that.scriptCall,_that.script,_that.presentation,_that.plan,_that.asked);case ChatRow_Notice() when notice != null:
return notice(_that.id,_that.text,_that.kind,_that.failedRun,_that.names);case ChatRow_UsageLimit() when usageLimit != null:
return usageLimit(_that.id,_that.limit);case ChatRow_Retry() when retry != null:
return retry(_that.id,_that.delayMs,_that.attempt,_that.max);case ChatRow_Question() when question != null:
return question(_that.id,_that.questionId,_that.runId,_that.prompts,_that.status,_that.answers);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String id,  String text,  List<AttachmentInfo> attachments,  bool steered,  String? botId)  user,required TResult Function( String id,  String text,  bool streaming,  bool finalAnswer)  assistant,required TResult Function( String id,  String text,  bool streaming)  thinking,required TResult Function( String id,  String summary,  PlatformInt64 failed,  PlatformInt64 count,  bool running)  toolGroup,required TResult Function( String id,  String title,  String? target,  ToolState state,  String details,  String? output,  List<DiffFile> files,  BigInt? durationMs,  bool inGroup,  bool? activityPinned,  bool scriptCall,  ToolScript? script,  PhoneToolPresentation? presentation,  String? plan,  AskedProjectCall? asked)  tool,required TResult Function( String id,  String text,  NoticeKind kind,  FailedRunNotice? failedRun,  List<String> names)  notice,required TResult Function( String id,  PhoneUsageLimit limit)  usageLimit,required TResult Function( String id,  int delayMs,  int attempt,  int max)  retry,required TResult Function( String id,  String questionId,  String runId,  List<QuestionPrompt> prompts,  PhoneQuestionStatus status,  List<String> answers)  question,}) {final _that = this;
switch (_that) {
case ChatRow_User():
return user(_that.id,_that.text,_that.attachments,_that.steered,_that.botId);case ChatRow_Assistant():
return assistant(_that.id,_that.text,_that.streaming,_that.finalAnswer);case ChatRow_Thinking():
return thinking(_that.id,_that.text,_that.streaming);case ChatRow_ToolGroup():
return toolGroup(_that.id,_that.summary,_that.failed,_that.count,_that.running);case ChatRow_Tool():
return tool(_that.id,_that.title,_that.target,_that.state,_that.details,_that.output,_that.files,_that.durationMs,_that.inGroup,_that.activityPinned,_that.scriptCall,_that.script,_that.presentation,_that.plan,_that.asked);case ChatRow_Notice():
return notice(_that.id,_that.text,_that.kind,_that.failedRun,_that.names);case ChatRow_UsageLimit():
return usageLimit(_that.id,_that.limit);case ChatRow_Retry():
return retry(_that.id,_that.delayMs,_that.attempt,_that.max);case ChatRow_Question():
return question(_that.id,_that.questionId,_that.runId,_that.prompts,_that.status,_that.answers);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String id,  String text,  List<AttachmentInfo> attachments,  bool steered,  String? botId)?  user,TResult? Function( String id,  String text,  bool streaming,  bool finalAnswer)?  assistant,TResult? Function( String id,  String text,  bool streaming)?  thinking,TResult? Function( String id,  String summary,  PlatformInt64 failed,  PlatformInt64 count,  bool running)?  toolGroup,TResult? Function( String id,  String title,  String? target,  ToolState state,  String details,  String? output,  List<DiffFile> files,  BigInt? durationMs,  bool inGroup,  bool? activityPinned,  bool scriptCall,  ToolScript? script,  PhoneToolPresentation? presentation,  String? plan,  AskedProjectCall? asked)?  tool,TResult? Function( String id,  String text,  NoticeKind kind,  FailedRunNotice? failedRun,  List<String> names)?  notice,TResult? Function( String id,  PhoneUsageLimit limit)?  usageLimit,TResult? Function( String id,  int delayMs,  int attempt,  int max)?  retry,TResult? Function( String id,  String questionId,  String runId,  List<QuestionPrompt> prompts,  PhoneQuestionStatus status,  List<String> answers)?  question,}) {final _that = this;
switch (_that) {
case ChatRow_User() when user != null:
return user(_that.id,_that.text,_that.attachments,_that.steered,_that.botId);case ChatRow_Assistant() when assistant != null:
return assistant(_that.id,_that.text,_that.streaming,_that.finalAnswer);case ChatRow_Thinking() when thinking != null:
return thinking(_that.id,_that.text,_that.streaming);case ChatRow_ToolGroup() when toolGroup != null:
return toolGroup(_that.id,_that.summary,_that.failed,_that.count,_that.running);case ChatRow_Tool() when tool != null:
return tool(_that.id,_that.title,_that.target,_that.state,_that.details,_that.output,_that.files,_that.durationMs,_that.inGroup,_that.activityPinned,_that.scriptCall,_that.script,_that.presentation,_that.plan,_that.asked);case ChatRow_Notice() when notice != null:
return notice(_that.id,_that.text,_that.kind,_that.failedRun,_that.names);case ChatRow_UsageLimit() when usageLimit != null:
return usageLimit(_that.id,_that.limit);case ChatRow_Retry() when retry != null:
return retry(_that.id,_that.delayMs,_that.attempt,_that.max);case ChatRow_Question() when question != null:
return question(_that.id,_that.questionId,_that.runId,_that.prompts,_that.status,_that.answers);case _:
  return null;

}
}

}

/// @nodoc


class ChatRow_User extends ChatRow {
  const ChatRow_User({required this.id, required this.text, required final  List<AttachmentInfo> attachments, required this.steered, this.botId}): _attachments = attachments,super._();
  

@override final  String id;
 final  String text;
 final  List<AttachmentInfo> _attachments;
 List<AttachmentInfo> get attachments {
  if (_attachments is EqualUnmodifiableListView) return _attachments;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_attachments);
}

 final  bool steered;
/// The bot that sent it where you would, as in a project chat it started.
 final  String? botId;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_UserCopyWith<ChatRow_User> get copyWith => _$ChatRow_UserCopyWithImpl<ChatRow_User>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_User&&(identical(other.id, id) || other.id == id)&&(identical(other.text, text) || other.text == text)&&const DeepCollectionEquality().equals(other._attachments, _attachments)&&(identical(other.steered, steered) || other.steered == steered)&&(identical(other.botId, botId) || other.botId == botId));
}


@override
int get hashCode => Object.hash(runtimeType,id,text,const DeepCollectionEquality().hash(_attachments),steered,botId);

@override
String toString() {
  return 'ChatRow.user(id: $id, text: $text, attachments: $attachments, steered: $steered, botId: $botId)';
}


}

/// @nodoc
abstract mixin class $ChatRow_UserCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_UserCopyWith(ChatRow_User value, $Res Function(ChatRow_User) _then) = _$ChatRow_UserCopyWithImpl;
@override @useResult
$Res call({
 String id, String text, List<AttachmentInfo> attachments, bool steered, String? botId
});




}
/// @nodoc
class _$ChatRow_UserCopyWithImpl<$Res>
    implements $ChatRow_UserCopyWith<$Res> {
  _$ChatRow_UserCopyWithImpl(this._self, this._then);

  final ChatRow_User _self;
  final $Res Function(ChatRow_User) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? text = null,Object? attachments = null,Object? steered = null,Object? botId = freezed,}) {
  return _then(ChatRow_User(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,text: null == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String,attachments: null == attachments ? _self._attachments : attachments // ignore: cast_nullable_to_non_nullable
as List<AttachmentInfo>,steered: null == steered ? _self.steered : steered // ignore: cast_nullable_to_non_nullable
as bool,botId: freezed == botId ? _self.botId : botId // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class ChatRow_Assistant extends ChatRow {
  const ChatRow_Assistant({required this.id, required this.text, required this.streaming, required this.finalAnswer}): super._();
  

@override final  String id;
 final  String text;
 final  bool streaming;
 final  bool finalAnswer;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_AssistantCopyWith<ChatRow_Assistant> get copyWith => _$ChatRow_AssistantCopyWithImpl<ChatRow_Assistant>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_Assistant&&(identical(other.id, id) || other.id == id)&&(identical(other.text, text) || other.text == text)&&(identical(other.streaming, streaming) || other.streaming == streaming)&&(identical(other.finalAnswer, finalAnswer) || other.finalAnswer == finalAnswer));
}


@override
int get hashCode => Object.hash(runtimeType,id,text,streaming,finalAnswer);

@override
String toString() {
  return 'ChatRow.assistant(id: $id, text: $text, streaming: $streaming, finalAnswer: $finalAnswer)';
}


}

/// @nodoc
abstract mixin class $ChatRow_AssistantCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_AssistantCopyWith(ChatRow_Assistant value, $Res Function(ChatRow_Assistant) _then) = _$ChatRow_AssistantCopyWithImpl;
@override @useResult
$Res call({
 String id, String text, bool streaming, bool finalAnswer
});




}
/// @nodoc
class _$ChatRow_AssistantCopyWithImpl<$Res>
    implements $ChatRow_AssistantCopyWith<$Res> {
  _$ChatRow_AssistantCopyWithImpl(this._self, this._then);

  final ChatRow_Assistant _self;
  final $Res Function(ChatRow_Assistant) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? text = null,Object? streaming = null,Object? finalAnswer = null,}) {
  return _then(ChatRow_Assistant(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,text: null == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String,streaming: null == streaming ? _self.streaming : streaming // ignore: cast_nullable_to_non_nullable
as bool,finalAnswer: null == finalAnswer ? _self.finalAnswer : finalAnswer // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class ChatRow_Thinking extends ChatRow {
  const ChatRow_Thinking({required this.id, required this.text, required this.streaming}): super._();
  

@override final  String id;
 final  String text;
 final  bool streaming;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_ThinkingCopyWith<ChatRow_Thinking> get copyWith => _$ChatRow_ThinkingCopyWithImpl<ChatRow_Thinking>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_Thinking&&(identical(other.id, id) || other.id == id)&&(identical(other.text, text) || other.text == text)&&(identical(other.streaming, streaming) || other.streaming == streaming));
}


@override
int get hashCode => Object.hash(runtimeType,id,text,streaming);

@override
String toString() {
  return 'ChatRow.thinking(id: $id, text: $text, streaming: $streaming)';
}


}

/// @nodoc
abstract mixin class $ChatRow_ThinkingCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_ThinkingCopyWith(ChatRow_Thinking value, $Res Function(ChatRow_Thinking) _then) = _$ChatRow_ThinkingCopyWithImpl;
@override @useResult
$Res call({
 String id, String text, bool streaming
});




}
/// @nodoc
class _$ChatRow_ThinkingCopyWithImpl<$Res>
    implements $ChatRow_ThinkingCopyWith<$Res> {
  _$ChatRow_ThinkingCopyWithImpl(this._self, this._then);

  final ChatRow_Thinking _self;
  final $Res Function(ChatRow_Thinking) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? text = null,Object? streaming = null,}) {
  return _then(ChatRow_Thinking(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,text: null == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String,streaming: null == streaming ? _self.streaming : streaming // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class ChatRow_ToolGroup extends ChatRow {
  const ChatRow_ToolGroup({required this.id, required this.summary, required this.failed, required this.count, required this.running}): super._();
  

@override final  String id;
/// "Read 2 files, ran 1 shell command"; a script counts as the calls it made.
 final  String summary;
 final  PlatformInt64 failed;
 final  PlatformInt64 count;
/// A call of the stretch is still working.
 final  bool running;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_ToolGroupCopyWith<ChatRow_ToolGroup> get copyWith => _$ChatRow_ToolGroupCopyWithImpl<ChatRow_ToolGroup>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_ToolGroup&&(identical(other.id, id) || other.id == id)&&(identical(other.summary, summary) || other.summary == summary)&&(identical(other.failed, failed) || other.failed == failed)&&(identical(other.count, count) || other.count == count)&&(identical(other.running, running) || other.running == running));
}


@override
int get hashCode => Object.hash(runtimeType,id,summary,failed,count,running);

@override
String toString() {
  return 'ChatRow.toolGroup(id: $id, summary: $summary, failed: $failed, count: $count, running: $running)';
}


}

/// @nodoc
abstract mixin class $ChatRow_ToolGroupCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_ToolGroupCopyWith(ChatRow_ToolGroup value, $Res Function(ChatRow_ToolGroup) _then) = _$ChatRow_ToolGroupCopyWithImpl;
@override @useResult
$Res call({
 String id, String summary, PlatformInt64 failed, PlatformInt64 count, bool running
});




}
/// @nodoc
class _$ChatRow_ToolGroupCopyWithImpl<$Res>
    implements $ChatRow_ToolGroupCopyWith<$Res> {
  _$ChatRow_ToolGroupCopyWithImpl(this._self, this._then);

  final ChatRow_ToolGroup _self;
  final $Res Function(ChatRow_ToolGroup) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? summary = null,Object? failed = null,Object? count = null,Object? running = null,}) {
  return _then(ChatRow_ToolGroup(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,summary: null == summary ? _self.summary : summary // ignore: cast_nullable_to_non_nullable
as String,failed: null == failed ? _self.failed : failed // ignore: cast_nullable_to_non_nullable
as PlatformInt64,count: null == count ? _self.count : count // ignore: cast_nullable_to_non_nullable
as PlatformInt64,running: null == running ? _self.running : running // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class ChatRow_Tool extends ChatRow {
  const ChatRow_Tool({required this.id, required this.title, this.target, required this.state, required this.details, this.output, required final  List<DiffFile> files, this.durationMs, required this.inGroup, this.activityPinned, required this.scriptCall, this.script, this.presentation, this.plan, this.asked}): _files = files,super._();
  

@override final  String id;
 final  String title;
 final  String? target;
 final  ToolState state;
 final  String details;
/// Exact result received for this call, separate from the expanded details.
 final  String? output;
 final  List<DiffFile> _files;
 List<DiffFile> get files {
  if (_files is EqualUnmodifiableListView) return _files;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_files);
}

/// How long the call ran, from the runtime; None while it has no time yet.
 final  BigInt? durationMs;
 final  bool inGroup;
/// A call that remains inspectable even when the turn's work is folded.
 final  bool? activityPinned;
/// A call a loaded script made. The Script view shows it in the script's card.
 final  bool scriptCall;
/// For a codemode `exec` call: its script, the calls it made and its output.
 final  ToolScript? script;
 final  PhoneToolPresentation? presentation;
/// A proposed plan's text. The row shows as an Implementation plan card.
 final  String? plan;
/// A bot asking a project's agent. The row shows as the Asked card.
 final  AskedProjectCall? asked;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_ToolCopyWith<ChatRow_Tool> get copyWith => _$ChatRow_ToolCopyWithImpl<ChatRow_Tool>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_Tool&&(identical(other.id, id) || other.id == id)&&(identical(other.title, title) || other.title == title)&&(identical(other.target, target) || other.target == target)&&(identical(other.state, state) || other.state == state)&&(identical(other.details, details) || other.details == details)&&(identical(other.output, output) || other.output == output)&&const DeepCollectionEquality().equals(other._files, _files)&&(identical(other.durationMs, durationMs) || other.durationMs == durationMs)&&(identical(other.inGroup, inGroup) || other.inGroup == inGroup)&&(identical(other.activityPinned, activityPinned) || other.activityPinned == activityPinned)&&(identical(other.scriptCall, scriptCall) || other.scriptCall == scriptCall)&&(identical(other.script, script) || other.script == script)&&(identical(other.presentation, presentation) || other.presentation == presentation)&&(identical(other.plan, plan) || other.plan == plan)&&(identical(other.asked, asked) || other.asked == asked));
}


@override
int get hashCode => Object.hash(runtimeType,id,title,target,state,details,output,const DeepCollectionEquality().hash(_files),durationMs,inGroup,activityPinned,scriptCall,script,presentation,plan,asked);

@override
String toString() {
  return 'ChatRow.tool(id: $id, title: $title, target: $target, state: $state, details: $details, output: $output, files: $files, durationMs: $durationMs, inGroup: $inGroup, activityPinned: $activityPinned, scriptCall: $scriptCall, script: $script, presentation: $presentation, plan: $plan, asked: $asked)';
}


}

/// @nodoc
abstract mixin class $ChatRow_ToolCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_ToolCopyWith(ChatRow_Tool value, $Res Function(ChatRow_Tool) _then) = _$ChatRow_ToolCopyWithImpl;
@override @useResult
$Res call({
 String id, String title, String? target, ToolState state, String details, String? output, List<DiffFile> files, BigInt? durationMs, bool inGroup, bool? activityPinned, bool scriptCall, ToolScript? script, PhoneToolPresentation? presentation, String? plan, AskedProjectCall? asked
});




}
/// @nodoc
class _$ChatRow_ToolCopyWithImpl<$Res>
    implements $ChatRow_ToolCopyWith<$Res> {
  _$ChatRow_ToolCopyWithImpl(this._self, this._then);

  final ChatRow_Tool _self;
  final $Res Function(ChatRow_Tool) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? title = null,Object? target = freezed,Object? state = null,Object? details = null,Object? output = freezed,Object? files = null,Object? durationMs = freezed,Object? inGroup = null,Object? activityPinned = freezed,Object? scriptCall = null,Object? script = freezed,Object? presentation = freezed,Object? plan = freezed,Object? asked = freezed,}) {
  return _then(ChatRow_Tool(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,title: null == title ? _self.title : title // ignore: cast_nullable_to_non_nullable
as String,target: freezed == target ? _self.target : target // ignore: cast_nullable_to_non_nullable
as String?,state: null == state ? _self.state : state // ignore: cast_nullable_to_non_nullable
as ToolState,details: null == details ? _self.details : details // ignore: cast_nullable_to_non_nullable
as String,output: freezed == output ? _self.output : output // ignore: cast_nullable_to_non_nullable
as String?,files: null == files ? _self._files : files // ignore: cast_nullable_to_non_nullable
as List<DiffFile>,durationMs: freezed == durationMs ? _self.durationMs : durationMs // ignore: cast_nullable_to_non_nullable
as BigInt?,inGroup: null == inGroup ? _self.inGroup : inGroup // ignore: cast_nullable_to_non_nullable
as bool,activityPinned: freezed == activityPinned ? _self.activityPinned : activityPinned // ignore: cast_nullable_to_non_nullable
as bool?,scriptCall: null == scriptCall ? _self.scriptCall : scriptCall // ignore: cast_nullable_to_non_nullable
as bool,script: freezed == script ? _self.script : script // ignore: cast_nullable_to_non_nullable
as ToolScript?,presentation: freezed == presentation ? _self.presentation : presentation // ignore: cast_nullable_to_non_nullable
as PhoneToolPresentation?,plan: freezed == plan ? _self.plan : plan // ignore: cast_nullable_to_non_nullable
as String?,asked: freezed == asked ? _self.asked : asked // ignore: cast_nullable_to_non_nullable
as AskedProjectCall?,
  ));
}


}

/// @nodoc


class ChatRow_Notice extends ChatRow {
  const ChatRow_Notice({required this.id, required this.text, required this.kind, this.failedRun, required final  List<String> names}): _names = names,super._();
  

@override final  String id;
 final  String text;
 final  NoticeKind kind;
 final  FailedRunNotice? failedRun;
/// A sent reminder's prompt names, in stack order; empty otherwise.
 final  List<String> _names;
/// A sent reminder's prompt names, in stack order; empty otherwise.
 List<String> get names {
  if (_names is EqualUnmodifiableListView) return _names;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_names);
}


/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_NoticeCopyWith<ChatRow_Notice> get copyWith => _$ChatRow_NoticeCopyWithImpl<ChatRow_Notice>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_Notice&&(identical(other.id, id) || other.id == id)&&(identical(other.text, text) || other.text == text)&&(identical(other.kind, kind) || other.kind == kind)&&(identical(other.failedRun, failedRun) || other.failedRun == failedRun)&&const DeepCollectionEquality().equals(other._names, _names));
}


@override
int get hashCode => Object.hash(runtimeType,id,text,kind,failedRun,const DeepCollectionEquality().hash(_names));

@override
String toString() {
  return 'ChatRow.notice(id: $id, text: $text, kind: $kind, failedRun: $failedRun, names: $names)';
}


}

/// @nodoc
abstract mixin class $ChatRow_NoticeCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_NoticeCopyWith(ChatRow_Notice value, $Res Function(ChatRow_Notice) _then) = _$ChatRow_NoticeCopyWithImpl;
@override @useResult
$Res call({
 String id, String text, NoticeKind kind, FailedRunNotice? failedRun, List<String> names
});




}
/// @nodoc
class _$ChatRow_NoticeCopyWithImpl<$Res>
    implements $ChatRow_NoticeCopyWith<$Res> {
  _$ChatRow_NoticeCopyWithImpl(this._self, this._then);

  final ChatRow_Notice _self;
  final $Res Function(ChatRow_Notice) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? text = null,Object? kind = null,Object? failedRun = freezed,Object? names = null,}) {
  return _then(ChatRow_Notice(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,text: null == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String,kind: null == kind ? _self.kind : kind // ignore: cast_nullable_to_non_nullable
as NoticeKind,failedRun: freezed == failedRun ? _self.failedRun : failedRun // ignore: cast_nullable_to_non_nullable
as FailedRunNotice?,names: null == names ? _self._names : names // ignore: cast_nullable_to_non_nullable
as List<String>,
  ));
}


}

/// @nodoc


class ChatRow_UsageLimit extends ChatRow {
  const ChatRow_UsageLimit({required this.id, required this.limit}): super._();
  

@override final  String id;
 final  PhoneUsageLimit limit;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_UsageLimitCopyWith<ChatRow_UsageLimit> get copyWith => _$ChatRow_UsageLimitCopyWithImpl<ChatRow_UsageLimit>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_UsageLimit&&(identical(other.id, id) || other.id == id)&&(identical(other.limit, limit) || other.limit == limit));
}


@override
int get hashCode => Object.hash(runtimeType,id,limit);

@override
String toString() {
  return 'ChatRow.usageLimit(id: $id, limit: $limit)';
}


}

/// @nodoc
abstract mixin class $ChatRow_UsageLimitCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_UsageLimitCopyWith(ChatRow_UsageLimit value, $Res Function(ChatRow_UsageLimit) _then) = _$ChatRow_UsageLimitCopyWithImpl;
@override @useResult
$Res call({
 String id, PhoneUsageLimit limit
});




}
/// @nodoc
class _$ChatRow_UsageLimitCopyWithImpl<$Res>
    implements $ChatRow_UsageLimitCopyWith<$Res> {
  _$ChatRow_UsageLimitCopyWithImpl(this._self, this._then);

  final ChatRow_UsageLimit _self;
  final $Res Function(ChatRow_UsageLimit) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? limit = null,}) {
  return _then(ChatRow_UsageLimit(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,limit: null == limit ? _self.limit : limit // ignore: cast_nullable_to_non_nullable
as PhoneUsageLimit,
  ));
}


}

/// @nodoc


class ChatRow_Retry extends ChatRow {
  const ChatRow_Retry({required this.id, required this.delayMs, required this.attempt, required this.max}): super._();
  

@override final  String id;
 final  int delayMs;
 final  int attempt;
 final  int max;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_RetryCopyWith<ChatRow_Retry> get copyWith => _$ChatRow_RetryCopyWithImpl<ChatRow_Retry>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_Retry&&(identical(other.id, id) || other.id == id)&&(identical(other.delayMs, delayMs) || other.delayMs == delayMs)&&(identical(other.attempt, attempt) || other.attempt == attempt)&&(identical(other.max, max) || other.max == max));
}


@override
int get hashCode => Object.hash(runtimeType,id,delayMs,attempt,max);

@override
String toString() {
  return 'ChatRow.retry(id: $id, delayMs: $delayMs, attempt: $attempt, max: $max)';
}


}

/// @nodoc
abstract mixin class $ChatRow_RetryCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_RetryCopyWith(ChatRow_Retry value, $Res Function(ChatRow_Retry) _then) = _$ChatRow_RetryCopyWithImpl;
@override @useResult
$Res call({
 String id, int delayMs, int attempt, int max
});




}
/// @nodoc
class _$ChatRow_RetryCopyWithImpl<$Res>
    implements $ChatRow_RetryCopyWith<$Res> {
  _$ChatRow_RetryCopyWithImpl(this._self, this._then);

  final ChatRow_Retry _self;
  final $Res Function(ChatRow_Retry) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? delayMs = null,Object? attempt = null,Object? max = null,}) {
  return _then(ChatRow_Retry(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,delayMs: null == delayMs ? _self.delayMs : delayMs // ignore: cast_nullable_to_non_nullable
as int,attempt: null == attempt ? _self.attempt : attempt // ignore: cast_nullable_to_non_nullable
as int,max: null == max ? _self.max : max // ignore: cast_nullable_to_non_nullable
as int,
  ));
}


}

/// @nodoc


class ChatRow_Question extends ChatRow {
  const ChatRow_Question({required this.id, required this.questionId, required this.runId, required final  List<QuestionPrompt> prompts, required this.status, required final  List<String> answers}): _prompts = prompts,_answers = answers,super._();
  

@override final  String id;
 final  String questionId;
 final  String runId;
 final  List<QuestionPrompt> _prompts;
 List<QuestionPrompt> get prompts {
  if (_prompts is EqualUnmodifiableListView) return _prompts;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_prompts);
}

 final  PhoneQuestionStatus status;
 final  List<String> _answers;
 List<String> get answers {
  if (_answers is EqualUnmodifiableListView) return _answers;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_answers);
}


/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ChatRow_QuestionCopyWith<ChatRow_Question> get copyWith => _$ChatRow_QuestionCopyWithImpl<ChatRow_Question>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ChatRow_Question&&(identical(other.id, id) || other.id == id)&&(identical(other.questionId, questionId) || other.questionId == questionId)&&(identical(other.runId, runId) || other.runId == runId)&&const DeepCollectionEquality().equals(other._prompts, _prompts)&&(identical(other.status, status) || other.status == status)&&const DeepCollectionEquality().equals(other._answers, _answers));
}


@override
int get hashCode => Object.hash(runtimeType,id,questionId,runId,const DeepCollectionEquality().hash(_prompts),status,const DeepCollectionEquality().hash(_answers));

@override
String toString() {
  return 'ChatRow.question(id: $id, questionId: $questionId, runId: $runId, prompts: $prompts, status: $status, answers: $answers)';
}


}

/// @nodoc
abstract mixin class $ChatRow_QuestionCopyWith<$Res> implements $ChatRowCopyWith<$Res> {
  factory $ChatRow_QuestionCopyWith(ChatRow_Question value, $Res Function(ChatRow_Question) _then) = _$ChatRow_QuestionCopyWithImpl;
@override @useResult
$Res call({
 String id, String questionId, String runId, List<QuestionPrompt> prompts, PhoneQuestionStatus status, List<String> answers
});




}
/// @nodoc
class _$ChatRow_QuestionCopyWithImpl<$Res>
    implements $ChatRow_QuestionCopyWith<$Res> {
  _$ChatRow_QuestionCopyWithImpl(this._self, this._then);

  final ChatRow_Question _self;
  final $Res Function(ChatRow_Question) _then;

/// Create a copy of ChatRow
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? questionId = null,Object? runId = null,Object? prompts = null,Object? status = null,Object? answers = null,}) {
  return _then(ChatRow_Question(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,questionId: null == questionId ? _self.questionId : questionId // ignore: cast_nullable_to_non_nullable
as String,runId: null == runId ? _self.runId : runId // ignore: cast_nullable_to_non_nullable
as String,prompts: null == prompts ? _self._prompts : prompts // ignore: cast_nullable_to_non_nullable
as List<QuestionPrompt>,status: null == status ? _self.status : status // ignore: cast_nullable_to_non_nullable
as PhoneQuestionStatus,answers: null == answers ? _self._answers : answers // ignore: cast_nullable_to_non_nullable
as List<String>,
  ));
}


}

/// @nodoc
mixin _$DashboardSpend {

 double get left; String get currency;
/// Create a copy of DashboardSpend
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$DashboardSpendCopyWith<DashboardSpend> get copyWith => _$DashboardSpendCopyWithImpl<DashboardSpend>(this as DashboardSpend, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is DashboardSpend&&(identical(other.left, left) || other.left == left)&&(identical(other.currency, currency) || other.currency == currency));
}


@override
int get hashCode => Object.hash(runtimeType,left,currency);

@override
String toString() {
  return 'DashboardSpend(left: $left, currency: $currency)';
}


}

/// @nodoc
abstract mixin class $DashboardSpendCopyWith<$Res>  {
  factory $DashboardSpendCopyWith(DashboardSpend value, $Res Function(DashboardSpend) _then) = _$DashboardSpendCopyWithImpl;
@useResult
$Res call({
 double left, String currency
});




}
/// @nodoc
class _$DashboardSpendCopyWithImpl<$Res>
    implements $DashboardSpendCopyWith<$Res> {
  _$DashboardSpendCopyWithImpl(this._self, this._then);

  final DashboardSpend _self;
  final $Res Function(DashboardSpend) _then;

/// Create a copy of DashboardSpend
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') @override $Res call({Object? left = null,Object? currency = null,}) {
  return _then(_self.copyWith(
left: null == left ? _self.left : left // ignore: cast_nullable_to_non_nullable
as double,currency: null == currency ? _self.currency : currency // ignore: cast_nullable_to_non_nullable
as String,
  ));
}

}


/// Adds pattern-matching-related methods to [DashboardSpend].
extension DashboardSpendPatterns on DashboardSpend {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( DashboardSpend_Budget value)?  budget,TResult Function( DashboardSpend_Balance value)?  balance,required TResult orElse(),}){
final _that = this;
switch (_that) {
case DashboardSpend_Budget() when budget != null:
return budget(_that);case DashboardSpend_Balance() when balance != null:
return balance(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( DashboardSpend_Budget value)  budget,required TResult Function( DashboardSpend_Balance value)  balance,}){
final _that = this;
switch (_that) {
case DashboardSpend_Budget():
return budget(_that);case DashboardSpend_Balance():
return balance(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( DashboardSpend_Budget value)?  budget,TResult? Function( DashboardSpend_Balance value)?  balance,}){
final _that = this;
switch (_that) {
case DashboardSpend_Budget() when budget != null:
return budget(_that);case DashboardSpend_Balance() when balance != null:
return balance(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( double left,  double limit,  String currency,  String? period)?  budget,TResult Function( double left,  String currency)?  balance,required TResult orElse(),}) {final _that = this;
switch (_that) {
case DashboardSpend_Budget() when budget != null:
return budget(_that.left,_that.limit,_that.currency,_that.period);case DashboardSpend_Balance() when balance != null:
return balance(_that.left,_that.currency);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( double left,  double limit,  String currency,  String? period)  budget,required TResult Function( double left,  String currency)  balance,}) {final _that = this;
switch (_that) {
case DashboardSpend_Budget():
return budget(_that.left,_that.limit,_that.currency,_that.period);case DashboardSpend_Balance():
return balance(_that.left,_that.currency);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( double left,  double limit,  String currency,  String? period)?  budget,TResult? Function( double left,  String currency)?  balance,}) {final _that = this;
switch (_that) {
case DashboardSpend_Budget() when budget != null:
return budget(_that.left,_that.limit,_that.currency,_that.period);case DashboardSpend_Balance() when balance != null:
return balance(_that.left,_that.currency);case _:
  return null;

}
}

}

/// @nodoc


class DashboardSpend_Budget extends DashboardSpend {
  const DashboardSpend_Budget({required this.left, required this.limit, required this.currency, this.period}): super._();
  

@override final  double left;
 final  double limit;
@override final  String currency;
 final  String? period;

/// Create a copy of DashboardSpend
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$DashboardSpend_BudgetCopyWith<DashboardSpend_Budget> get copyWith => _$DashboardSpend_BudgetCopyWithImpl<DashboardSpend_Budget>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is DashboardSpend_Budget&&(identical(other.left, left) || other.left == left)&&(identical(other.limit, limit) || other.limit == limit)&&(identical(other.currency, currency) || other.currency == currency)&&(identical(other.period, period) || other.period == period));
}


@override
int get hashCode => Object.hash(runtimeType,left,limit,currency,period);

@override
String toString() {
  return 'DashboardSpend.budget(left: $left, limit: $limit, currency: $currency, period: $period)';
}


}

/// @nodoc
abstract mixin class $DashboardSpend_BudgetCopyWith<$Res> implements $DashboardSpendCopyWith<$Res> {
  factory $DashboardSpend_BudgetCopyWith(DashboardSpend_Budget value, $Res Function(DashboardSpend_Budget) _then) = _$DashboardSpend_BudgetCopyWithImpl;
@override @useResult
$Res call({
 double left, double limit, String currency, String? period
});




}
/// @nodoc
class _$DashboardSpend_BudgetCopyWithImpl<$Res>
    implements $DashboardSpend_BudgetCopyWith<$Res> {
  _$DashboardSpend_BudgetCopyWithImpl(this._self, this._then);

  final DashboardSpend_Budget _self;
  final $Res Function(DashboardSpend_Budget) _then;

/// Create a copy of DashboardSpend
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? left = null,Object? limit = null,Object? currency = null,Object? period = freezed,}) {
  return _then(DashboardSpend_Budget(
left: null == left ? _self.left : left // ignore: cast_nullable_to_non_nullable
as double,limit: null == limit ? _self.limit : limit // ignore: cast_nullable_to_non_nullable
as double,currency: null == currency ? _self.currency : currency // ignore: cast_nullable_to_non_nullable
as String,period: freezed == period ? _self.period : period // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class DashboardSpend_Balance extends DashboardSpend {
  const DashboardSpend_Balance({required this.left, required this.currency}): super._();
  

@override final  double left;
@override final  String currency;

/// Create a copy of DashboardSpend
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$DashboardSpend_BalanceCopyWith<DashboardSpend_Balance> get copyWith => _$DashboardSpend_BalanceCopyWithImpl<DashboardSpend_Balance>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is DashboardSpend_Balance&&(identical(other.left, left) || other.left == left)&&(identical(other.currency, currency) || other.currency == currency));
}


@override
int get hashCode => Object.hash(runtimeType,left,currency);

@override
String toString() {
  return 'DashboardSpend.balance(left: $left, currency: $currency)';
}


}

/// @nodoc
abstract mixin class $DashboardSpend_BalanceCopyWith<$Res> implements $DashboardSpendCopyWith<$Res> {
  factory $DashboardSpend_BalanceCopyWith(DashboardSpend_Balance value, $Res Function(DashboardSpend_Balance) _then) = _$DashboardSpend_BalanceCopyWithImpl;
@override @useResult
$Res call({
 double left, String currency
});




}
/// @nodoc
class _$DashboardSpend_BalanceCopyWithImpl<$Res>
    implements $DashboardSpend_BalanceCopyWith<$Res> {
  _$DashboardSpend_BalanceCopyWithImpl(this._self, this._then);

  final DashboardSpend_Balance _self;
  final $Res Function(DashboardSpend_Balance) _then;

/// Create a copy of DashboardSpend
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? left = null,Object? currency = null,}) {
  return _then(DashboardSpend_Balance(
left: null == left ? _self.left : left // ignore: cast_nullable_to_non_nullable
as double,currency: null == currency ? _self.currency : currency // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$GoalIntent {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is GoalIntent);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'GoalIntent()';
}


}

/// @nodoc
class $GoalIntentCopyWith<$Res>  {
$GoalIntentCopyWith(GoalIntent _, $Res Function(GoalIntent) __);
}


/// Adds pattern-matching-related methods to [GoalIntent].
extension GoalIntentPatterns on GoalIntent {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( GoalIntent_Show value)?  show_,TResult Function( GoalIntent_Set value)?  set_,TResult Function( GoalIntent_Clear value)?  clear,required TResult orElse(),}){
final _that = this;
switch (_that) {
case GoalIntent_Show() when show_ != null:
return show_(_that);case GoalIntent_Set() when set_ != null:
return set_(_that);case GoalIntent_Clear() when clear != null:
return clear(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( GoalIntent_Show value)  show_,required TResult Function( GoalIntent_Set value)  set_,required TResult Function( GoalIntent_Clear value)  clear,}){
final _that = this;
switch (_that) {
case GoalIntent_Show():
return show_(_that);case GoalIntent_Set():
return set_(_that);case GoalIntent_Clear():
return clear(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( GoalIntent_Show value)?  show_,TResult? Function( GoalIntent_Set value)?  set_,TResult? Function( GoalIntent_Clear value)?  clear,}){
final _that = this;
switch (_that) {
case GoalIntent_Show() when show_ != null:
return show_(_that);case GoalIntent_Set() when set_ != null:
return set_(_that);case GoalIntent_Clear() when clear != null:
return clear(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  show_,TResult Function( String value)?  set_,TResult Function()?  clear,required TResult orElse(),}) {final _that = this;
switch (_that) {
case GoalIntent_Show() when show_ != null:
return show_();case GoalIntent_Set() when set_ != null:
return set_(_that.value);case GoalIntent_Clear() when clear != null:
return clear();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  show_,required TResult Function( String value)  set_,required TResult Function()  clear,}) {final _that = this;
switch (_that) {
case GoalIntent_Show():
return show_();case GoalIntent_Set():
return set_(_that.value);case GoalIntent_Clear():
return clear();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  show_,TResult? Function( String value)?  set_,TResult? Function()?  clear,}) {final _that = this;
switch (_that) {
case GoalIntent_Show() when show_ != null:
return show_();case GoalIntent_Set() when set_ != null:
return set_(_that.value);case GoalIntent_Clear() when clear != null:
return clear();case _:
  return null;

}
}

}

/// @nodoc


class GoalIntent_Show extends GoalIntent {
  const GoalIntent_Show(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is GoalIntent_Show);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'GoalIntent.show_()';
}


}




/// @nodoc


class GoalIntent_Set extends GoalIntent {
  const GoalIntent_Set({required this.value}): super._();
  

 final  String value;

/// Create a copy of GoalIntent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$GoalIntent_SetCopyWith<GoalIntent_Set> get copyWith => _$GoalIntent_SetCopyWithImpl<GoalIntent_Set>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is GoalIntent_Set&&(identical(other.value, value) || other.value == value));
}


@override
int get hashCode => Object.hash(runtimeType,value);

@override
String toString() {
  return 'GoalIntent.set_(value: $value)';
}


}

/// @nodoc
abstract mixin class $GoalIntent_SetCopyWith<$Res> implements $GoalIntentCopyWith<$Res> {
  factory $GoalIntent_SetCopyWith(GoalIntent_Set value, $Res Function(GoalIntent_Set) _then) = _$GoalIntent_SetCopyWithImpl;
@useResult
$Res call({
 String value
});




}
/// @nodoc
class _$GoalIntent_SetCopyWithImpl<$Res>
    implements $GoalIntent_SetCopyWith<$Res> {
  _$GoalIntent_SetCopyWithImpl(this._self, this._then);

  final GoalIntent_Set _self;
  final $Res Function(GoalIntent_Set) _then;

/// Create a copy of GoalIntent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? value = null,}) {
  return _then(GoalIntent_Set(
value: null == value ? _self.value : value // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class GoalIntent_Clear extends GoalIntent {
  const GoalIntent_Clear(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is GoalIntent_Clear);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'GoalIntent.clear()';
}


}




/// @nodoc
mixin _$MachineUpdate {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'MachineUpdate()';
}


}

/// @nodoc
class $MachineUpdateCopyWith<$Res>  {
$MachineUpdateCopyWith(MachineUpdate _, $Res Function(MachineUpdate) __);
}


/// Adds pattern-matching-related methods to [MachineUpdate].
extension MachineUpdatePatterns on MachineUpdate {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( MachineUpdate_AttentionChanged value)?  attentionChanged,TResult Function( MachineUpdate_RunChanged value)?  runChanged,TResult Function( MachineUpdate_RunSettled value)?  runSettled,TResult Function( MachineUpdate_WorkersChanged value)?  workersChanged,TResult Function( MachineUpdate_DataChanged value)?  dataChanged,TResult Function( MachineUpdate_Reconnecting value)?  reconnecting,TResult Function( MachineUpdate_Ended value)?  ended,required TResult orElse(),}){
final _that = this;
switch (_that) {
case MachineUpdate_AttentionChanged() when attentionChanged != null:
return attentionChanged(_that);case MachineUpdate_RunChanged() when runChanged != null:
return runChanged(_that);case MachineUpdate_RunSettled() when runSettled != null:
return runSettled(_that);case MachineUpdate_WorkersChanged() when workersChanged != null:
return workersChanged(_that);case MachineUpdate_DataChanged() when dataChanged != null:
return dataChanged(_that);case MachineUpdate_Reconnecting() when reconnecting != null:
return reconnecting(_that);case MachineUpdate_Ended() when ended != null:
return ended(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( MachineUpdate_AttentionChanged value)  attentionChanged,required TResult Function( MachineUpdate_RunChanged value)  runChanged,required TResult Function( MachineUpdate_RunSettled value)  runSettled,required TResult Function( MachineUpdate_WorkersChanged value)  workersChanged,required TResult Function( MachineUpdate_DataChanged value)  dataChanged,required TResult Function( MachineUpdate_Reconnecting value)  reconnecting,required TResult Function( MachineUpdate_Ended value)  ended,}){
final _that = this;
switch (_that) {
case MachineUpdate_AttentionChanged():
return attentionChanged(_that);case MachineUpdate_RunChanged():
return runChanged(_that);case MachineUpdate_RunSettled():
return runSettled(_that);case MachineUpdate_WorkersChanged():
return workersChanged(_that);case MachineUpdate_DataChanged():
return dataChanged(_that);case MachineUpdate_Reconnecting():
return reconnecting(_that);case MachineUpdate_Ended():
return ended(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( MachineUpdate_AttentionChanged value)?  attentionChanged,TResult? Function( MachineUpdate_RunChanged value)?  runChanged,TResult? Function( MachineUpdate_RunSettled value)?  runSettled,TResult? Function( MachineUpdate_WorkersChanged value)?  workersChanged,TResult? Function( MachineUpdate_DataChanged value)?  dataChanged,TResult? Function( MachineUpdate_Reconnecting value)?  reconnecting,TResult? Function( MachineUpdate_Ended value)?  ended,}){
final _that = this;
switch (_that) {
case MachineUpdate_AttentionChanged() when attentionChanged != null:
return attentionChanged(_that);case MachineUpdate_RunChanged() when runChanged != null:
return runChanged(_that);case MachineUpdate_RunSettled() when runSettled != null:
return runSettled(_that);case MachineUpdate_WorkersChanged() when workersChanged != null:
return workersChanged(_that);case MachineUpdate_DataChanged() when dataChanged != null:
return dataChanged(_that);case MachineUpdate_Reconnecting() when reconnecting != null:
return reconnecting(_that);case MachineUpdate_Ended() when ended != null:
return ended(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( int count)?  attentionChanged,TResult Function( String runId,  PlatformInt64 chatId,  String status,  String? step)?  runChanged,TResult Function( String runId)?  runSettled,TResult Function( PlatformInt64 chatId)?  workersChanged,TResult Function( String machineId,  PhoneChangeDomain domain)?  dataChanged,TResult Function( String reason)?  reconnecting,TResult Function( String reason)?  ended,required TResult orElse(),}) {final _that = this;
switch (_that) {
case MachineUpdate_AttentionChanged() when attentionChanged != null:
return attentionChanged(_that.count);case MachineUpdate_RunChanged() when runChanged != null:
return runChanged(_that.runId,_that.chatId,_that.status,_that.step);case MachineUpdate_RunSettled() when runSettled != null:
return runSettled(_that.runId);case MachineUpdate_WorkersChanged() when workersChanged != null:
return workersChanged(_that.chatId);case MachineUpdate_DataChanged() when dataChanged != null:
return dataChanged(_that.machineId,_that.domain);case MachineUpdate_Reconnecting() when reconnecting != null:
return reconnecting(_that.reason);case MachineUpdate_Ended() when ended != null:
return ended(_that.reason);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( int count)  attentionChanged,required TResult Function( String runId,  PlatformInt64 chatId,  String status,  String? step)  runChanged,required TResult Function( String runId)  runSettled,required TResult Function( PlatformInt64 chatId)  workersChanged,required TResult Function( String machineId,  PhoneChangeDomain domain)  dataChanged,required TResult Function( String reason)  reconnecting,required TResult Function( String reason)  ended,}) {final _that = this;
switch (_that) {
case MachineUpdate_AttentionChanged():
return attentionChanged(_that.count);case MachineUpdate_RunChanged():
return runChanged(_that.runId,_that.chatId,_that.status,_that.step);case MachineUpdate_RunSettled():
return runSettled(_that.runId);case MachineUpdate_WorkersChanged():
return workersChanged(_that.chatId);case MachineUpdate_DataChanged():
return dataChanged(_that.machineId,_that.domain);case MachineUpdate_Reconnecting():
return reconnecting(_that.reason);case MachineUpdate_Ended():
return ended(_that.reason);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( int count)?  attentionChanged,TResult? Function( String runId,  PlatformInt64 chatId,  String status,  String? step)?  runChanged,TResult? Function( String runId)?  runSettled,TResult? Function( PlatformInt64 chatId)?  workersChanged,TResult? Function( String machineId,  PhoneChangeDomain domain)?  dataChanged,TResult? Function( String reason)?  reconnecting,TResult? Function( String reason)?  ended,}) {final _that = this;
switch (_that) {
case MachineUpdate_AttentionChanged() when attentionChanged != null:
return attentionChanged(_that.count);case MachineUpdate_RunChanged() when runChanged != null:
return runChanged(_that.runId,_that.chatId,_that.status,_that.step);case MachineUpdate_RunSettled() when runSettled != null:
return runSettled(_that.runId);case MachineUpdate_WorkersChanged() when workersChanged != null:
return workersChanged(_that.chatId);case MachineUpdate_DataChanged() when dataChanged != null:
return dataChanged(_that.machineId,_that.domain);case MachineUpdate_Reconnecting() when reconnecting != null:
return reconnecting(_that.reason);case MachineUpdate_Ended() when ended != null:
return ended(_that.reason);case _:
  return null;

}
}

}

/// @nodoc


class MachineUpdate_AttentionChanged extends MachineUpdate {
  const MachineUpdate_AttentionChanged({required this.count}): super._();
  

 final  int count;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$MachineUpdate_AttentionChangedCopyWith<MachineUpdate_AttentionChanged> get copyWith => _$MachineUpdate_AttentionChangedCopyWithImpl<MachineUpdate_AttentionChanged>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate_AttentionChanged&&(identical(other.count, count) || other.count == count));
}


@override
int get hashCode => Object.hash(runtimeType,count);

@override
String toString() {
  return 'MachineUpdate.attentionChanged(count: $count)';
}


}

/// @nodoc
abstract mixin class $MachineUpdate_AttentionChangedCopyWith<$Res> implements $MachineUpdateCopyWith<$Res> {
  factory $MachineUpdate_AttentionChangedCopyWith(MachineUpdate_AttentionChanged value, $Res Function(MachineUpdate_AttentionChanged) _then) = _$MachineUpdate_AttentionChangedCopyWithImpl;
@useResult
$Res call({
 int count
});




}
/// @nodoc
class _$MachineUpdate_AttentionChangedCopyWithImpl<$Res>
    implements $MachineUpdate_AttentionChangedCopyWith<$Res> {
  _$MachineUpdate_AttentionChangedCopyWithImpl(this._self, this._then);

  final MachineUpdate_AttentionChanged _self;
  final $Res Function(MachineUpdate_AttentionChanged) _then;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? count = null,}) {
  return _then(MachineUpdate_AttentionChanged(
count: null == count ? _self.count : count // ignore: cast_nullable_to_non_nullable
as int,
  ));
}


}

/// @nodoc


class MachineUpdate_RunChanged extends MachineUpdate {
  const MachineUpdate_RunChanged({required this.runId, required this.chatId, required this.status, this.step}): super._();
  

 final  String runId;
 final  PlatformInt64 chatId;
 final  String status;
 final  String? step;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$MachineUpdate_RunChangedCopyWith<MachineUpdate_RunChanged> get copyWith => _$MachineUpdate_RunChangedCopyWithImpl<MachineUpdate_RunChanged>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate_RunChanged&&(identical(other.runId, runId) || other.runId == runId)&&(identical(other.chatId, chatId) || other.chatId == chatId)&&(identical(other.status, status) || other.status == status)&&(identical(other.step, step) || other.step == step));
}


@override
int get hashCode => Object.hash(runtimeType,runId,chatId,status,step);

@override
String toString() {
  return 'MachineUpdate.runChanged(runId: $runId, chatId: $chatId, status: $status, step: $step)';
}


}

/// @nodoc
abstract mixin class $MachineUpdate_RunChangedCopyWith<$Res> implements $MachineUpdateCopyWith<$Res> {
  factory $MachineUpdate_RunChangedCopyWith(MachineUpdate_RunChanged value, $Res Function(MachineUpdate_RunChanged) _then) = _$MachineUpdate_RunChangedCopyWithImpl;
@useResult
$Res call({
 String runId, PlatformInt64 chatId, String status, String? step
});




}
/// @nodoc
class _$MachineUpdate_RunChangedCopyWithImpl<$Res>
    implements $MachineUpdate_RunChangedCopyWith<$Res> {
  _$MachineUpdate_RunChangedCopyWithImpl(this._self, this._then);

  final MachineUpdate_RunChanged _self;
  final $Res Function(MachineUpdate_RunChanged) _then;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? runId = null,Object? chatId = null,Object? status = null,Object? step = freezed,}) {
  return _then(MachineUpdate_RunChanged(
runId: null == runId ? _self.runId : runId // ignore: cast_nullable_to_non_nullable
as String,chatId: null == chatId ? _self.chatId : chatId // ignore: cast_nullable_to_non_nullable
as PlatformInt64,status: null == status ? _self.status : status // ignore: cast_nullable_to_non_nullable
as String,step: freezed == step ? _self.step : step // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class MachineUpdate_RunSettled extends MachineUpdate {
  const MachineUpdate_RunSettled({required this.runId}): super._();
  

 final  String runId;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$MachineUpdate_RunSettledCopyWith<MachineUpdate_RunSettled> get copyWith => _$MachineUpdate_RunSettledCopyWithImpl<MachineUpdate_RunSettled>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate_RunSettled&&(identical(other.runId, runId) || other.runId == runId));
}


@override
int get hashCode => Object.hash(runtimeType,runId);

@override
String toString() {
  return 'MachineUpdate.runSettled(runId: $runId)';
}


}

/// @nodoc
abstract mixin class $MachineUpdate_RunSettledCopyWith<$Res> implements $MachineUpdateCopyWith<$Res> {
  factory $MachineUpdate_RunSettledCopyWith(MachineUpdate_RunSettled value, $Res Function(MachineUpdate_RunSettled) _then) = _$MachineUpdate_RunSettledCopyWithImpl;
@useResult
$Res call({
 String runId
});




}
/// @nodoc
class _$MachineUpdate_RunSettledCopyWithImpl<$Res>
    implements $MachineUpdate_RunSettledCopyWith<$Res> {
  _$MachineUpdate_RunSettledCopyWithImpl(this._self, this._then);

  final MachineUpdate_RunSettled _self;
  final $Res Function(MachineUpdate_RunSettled) _then;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? runId = null,}) {
  return _then(MachineUpdate_RunSettled(
runId: null == runId ? _self.runId : runId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class MachineUpdate_WorkersChanged extends MachineUpdate {
  const MachineUpdate_WorkersChanged({required this.chatId}): super._();
  

 final  PlatformInt64 chatId;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$MachineUpdate_WorkersChangedCopyWith<MachineUpdate_WorkersChanged> get copyWith => _$MachineUpdate_WorkersChangedCopyWithImpl<MachineUpdate_WorkersChanged>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate_WorkersChanged&&(identical(other.chatId, chatId) || other.chatId == chatId));
}


@override
int get hashCode => Object.hash(runtimeType,chatId);

@override
String toString() {
  return 'MachineUpdate.workersChanged(chatId: $chatId)';
}


}

/// @nodoc
abstract mixin class $MachineUpdate_WorkersChangedCopyWith<$Res> implements $MachineUpdateCopyWith<$Res> {
  factory $MachineUpdate_WorkersChangedCopyWith(MachineUpdate_WorkersChanged value, $Res Function(MachineUpdate_WorkersChanged) _then) = _$MachineUpdate_WorkersChangedCopyWithImpl;
@useResult
$Res call({
 PlatformInt64 chatId
});




}
/// @nodoc
class _$MachineUpdate_WorkersChangedCopyWithImpl<$Res>
    implements $MachineUpdate_WorkersChangedCopyWith<$Res> {
  _$MachineUpdate_WorkersChangedCopyWithImpl(this._self, this._then);

  final MachineUpdate_WorkersChanged _self;
  final $Res Function(MachineUpdate_WorkersChanged) _then;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? chatId = null,}) {
  return _then(MachineUpdate_WorkersChanged(
chatId: null == chatId ? _self.chatId : chatId // ignore: cast_nullable_to_non_nullable
as PlatformInt64,
  ));
}


}

/// @nodoc


class MachineUpdate_DataChanged extends MachineUpdate {
  const MachineUpdate_DataChanged({required this.machineId, required this.domain}): super._();
  

 final  String machineId;
 final  PhoneChangeDomain domain;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$MachineUpdate_DataChangedCopyWith<MachineUpdate_DataChanged> get copyWith => _$MachineUpdate_DataChangedCopyWithImpl<MachineUpdate_DataChanged>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate_DataChanged&&(identical(other.machineId, machineId) || other.machineId == machineId)&&(identical(other.domain, domain) || other.domain == domain));
}


@override
int get hashCode => Object.hash(runtimeType,machineId,domain);

@override
String toString() {
  return 'MachineUpdate.dataChanged(machineId: $machineId, domain: $domain)';
}


}

/// @nodoc
abstract mixin class $MachineUpdate_DataChangedCopyWith<$Res> implements $MachineUpdateCopyWith<$Res> {
  factory $MachineUpdate_DataChangedCopyWith(MachineUpdate_DataChanged value, $Res Function(MachineUpdate_DataChanged) _then) = _$MachineUpdate_DataChangedCopyWithImpl;
@useResult
$Res call({
 String machineId, PhoneChangeDomain domain
});




}
/// @nodoc
class _$MachineUpdate_DataChangedCopyWithImpl<$Res>
    implements $MachineUpdate_DataChangedCopyWith<$Res> {
  _$MachineUpdate_DataChangedCopyWithImpl(this._self, this._then);

  final MachineUpdate_DataChanged _self;
  final $Res Function(MachineUpdate_DataChanged) _then;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? machineId = null,Object? domain = null,}) {
  return _then(MachineUpdate_DataChanged(
machineId: null == machineId ? _self.machineId : machineId // ignore: cast_nullable_to_non_nullable
as String,domain: null == domain ? _self.domain : domain // ignore: cast_nullable_to_non_nullable
as PhoneChangeDomain,
  ));
}


}

/// @nodoc


class MachineUpdate_Reconnecting extends MachineUpdate {
  const MachineUpdate_Reconnecting({required this.reason}): super._();
  

 final  String reason;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$MachineUpdate_ReconnectingCopyWith<MachineUpdate_Reconnecting> get copyWith => _$MachineUpdate_ReconnectingCopyWithImpl<MachineUpdate_Reconnecting>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate_Reconnecting&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,reason);

@override
String toString() {
  return 'MachineUpdate.reconnecting(reason: $reason)';
}


}

/// @nodoc
abstract mixin class $MachineUpdate_ReconnectingCopyWith<$Res> implements $MachineUpdateCopyWith<$Res> {
  factory $MachineUpdate_ReconnectingCopyWith(MachineUpdate_Reconnecting value, $Res Function(MachineUpdate_Reconnecting) _then) = _$MachineUpdate_ReconnectingCopyWithImpl;
@useResult
$Res call({
 String reason
});




}
/// @nodoc
class _$MachineUpdate_ReconnectingCopyWithImpl<$Res>
    implements $MachineUpdate_ReconnectingCopyWith<$Res> {
  _$MachineUpdate_ReconnectingCopyWithImpl(this._self, this._then);

  final MachineUpdate_Reconnecting _self;
  final $Res Function(MachineUpdate_Reconnecting) _then;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? reason = null,}) {
  return _then(MachineUpdate_Reconnecting(
reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class MachineUpdate_Ended extends MachineUpdate {
  const MachineUpdate_Ended({required this.reason}): super._();
  

 final  String reason;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$MachineUpdate_EndedCopyWith<MachineUpdate_Ended> get copyWith => _$MachineUpdate_EndedCopyWithImpl<MachineUpdate_Ended>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MachineUpdate_Ended&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,reason);

@override
String toString() {
  return 'MachineUpdate.ended(reason: $reason)';
}


}

/// @nodoc
abstract mixin class $MachineUpdate_EndedCopyWith<$Res> implements $MachineUpdateCopyWith<$Res> {
  factory $MachineUpdate_EndedCopyWith(MachineUpdate_Ended value, $Res Function(MachineUpdate_Ended) _then) = _$MachineUpdate_EndedCopyWithImpl;
@useResult
$Res call({
 String reason
});




}
/// @nodoc
class _$MachineUpdate_EndedCopyWithImpl<$Res>
    implements $MachineUpdate_EndedCopyWith<$Res> {
  _$MachineUpdate_EndedCopyWithImpl(this._self, this._then);

  final MachineUpdate_Ended _self;
  final $Res Function(MachineUpdate_Ended) _then;

/// Create a copy of MachineUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? reason = null,}) {
  return _then(MachineUpdate_Ended(
reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$ModelRuleScope {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ModelRuleScope);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'ModelRuleScope()';
}


}

/// @nodoc
class $ModelRuleScopeCopyWith<$Res>  {
$ModelRuleScopeCopyWith(ModelRuleScope _, $Res Function(ModelRuleScope) __);
}


/// Adds pattern-matching-related methods to [ModelRuleScope].
extension ModelRuleScopePatterns on ModelRuleScope {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( ModelRuleScope_All value)?  all,TResult Function( ModelRuleScope_Provider value)?  provider,TResult Function( ModelRuleScope_Model value)?  model,required TResult orElse(),}){
final _that = this;
switch (_that) {
case ModelRuleScope_All() when all != null:
return all(_that);case ModelRuleScope_Provider() when provider != null:
return provider(_that);case ModelRuleScope_Model() when model != null:
return model(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( ModelRuleScope_All value)  all,required TResult Function( ModelRuleScope_Provider value)  provider,required TResult Function( ModelRuleScope_Model value)  model,}){
final _that = this;
switch (_that) {
case ModelRuleScope_All():
return all(_that);case ModelRuleScope_Provider():
return provider(_that);case ModelRuleScope_Model():
return model(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( ModelRuleScope_All value)?  all,TResult? Function( ModelRuleScope_Provider value)?  provider,TResult? Function( ModelRuleScope_Model value)?  model,}){
final _that = this;
switch (_that) {
case ModelRuleScope_All() when all != null:
return all(_that);case ModelRuleScope_Provider() when provider != null:
return provider(_that);case ModelRuleScope_Model() when model != null:
return model(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  all,TResult Function( String id)?  provider,TResult Function( String id)?  model,required TResult orElse(),}) {final _that = this;
switch (_that) {
case ModelRuleScope_All() when all != null:
return all();case ModelRuleScope_Provider() when provider != null:
return provider(_that.id);case ModelRuleScope_Model() when model != null:
return model(_that.id);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  all,required TResult Function( String id)  provider,required TResult Function( String id)  model,}) {final _that = this;
switch (_that) {
case ModelRuleScope_All():
return all();case ModelRuleScope_Provider():
return provider(_that.id);case ModelRuleScope_Model():
return model(_that.id);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  all,TResult? Function( String id)?  provider,TResult? Function( String id)?  model,}) {final _that = this;
switch (_that) {
case ModelRuleScope_All() when all != null:
return all();case ModelRuleScope_Provider() when provider != null:
return provider(_that.id);case ModelRuleScope_Model() when model != null:
return model(_that.id);case _:
  return null;

}
}

}

/// @nodoc


class ModelRuleScope_All extends ModelRuleScope {
  const ModelRuleScope_All(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ModelRuleScope_All);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'ModelRuleScope.all()';
}


}




/// @nodoc


class ModelRuleScope_Provider extends ModelRuleScope {
  const ModelRuleScope_Provider({required this.id}): super._();
  

 final  String id;

/// Create a copy of ModelRuleScope
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ModelRuleScope_ProviderCopyWith<ModelRuleScope_Provider> get copyWith => _$ModelRuleScope_ProviderCopyWithImpl<ModelRuleScope_Provider>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ModelRuleScope_Provider&&(identical(other.id, id) || other.id == id));
}


@override
int get hashCode => Object.hash(runtimeType,id);

@override
String toString() {
  return 'ModelRuleScope.provider(id: $id)';
}


}

/// @nodoc
abstract mixin class $ModelRuleScope_ProviderCopyWith<$Res> implements $ModelRuleScopeCopyWith<$Res> {
  factory $ModelRuleScope_ProviderCopyWith(ModelRuleScope_Provider value, $Res Function(ModelRuleScope_Provider) _then) = _$ModelRuleScope_ProviderCopyWithImpl;
@useResult
$Res call({
 String id
});




}
/// @nodoc
class _$ModelRuleScope_ProviderCopyWithImpl<$Res>
    implements $ModelRuleScope_ProviderCopyWith<$Res> {
  _$ModelRuleScope_ProviderCopyWithImpl(this._self, this._then);

  final ModelRuleScope_Provider _self;
  final $Res Function(ModelRuleScope_Provider) _then;

/// Create a copy of ModelRuleScope
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? id = null,}) {
  return _then(ModelRuleScope_Provider(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class ModelRuleScope_Model extends ModelRuleScope {
  const ModelRuleScope_Model({required this.id}): super._();
  

 final  String id;

/// Create a copy of ModelRuleScope
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$ModelRuleScope_ModelCopyWith<ModelRuleScope_Model> get copyWith => _$ModelRuleScope_ModelCopyWithImpl<ModelRuleScope_Model>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is ModelRuleScope_Model&&(identical(other.id, id) || other.id == id));
}


@override
int get hashCode => Object.hash(runtimeType,id);

@override
String toString() {
  return 'ModelRuleScope.model(id: $id)';
}


}

/// @nodoc
abstract mixin class $ModelRuleScope_ModelCopyWith<$Res> implements $ModelRuleScopeCopyWith<$Res> {
  factory $ModelRuleScope_ModelCopyWith(ModelRuleScope_Model value, $Res Function(ModelRuleScope_Model) _then) = _$ModelRuleScope_ModelCopyWithImpl;
@useResult
$Res call({
 String id
});




}
/// @nodoc
class _$ModelRuleScope_ModelCopyWithImpl<$Res>
    implements $ModelRuleScope_ModelCopyWith<$Res> {
  _$ModelRuleScope_ModelCopyWithImpl(this._self, this._then);

  final ModelRuleScope_Model _self;
  final $Res Function(ModelRuleScope_Model) _then;

/// Create a copy of ModelRuleScope
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? id = null,}) {
  return _then(ModelRuleScope_Model(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$PhoneBlockContent {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBlockContent);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneBlockContent()';
}


}

/// @nodoc
class $PhoneBlockContentCopyWith<$Res>  {
$PhoneBlockContentCopyWith(PhoneBlockContent _, $Res Function(PhoneBlockContent) __);
}


/// Adds pattern-matching-related methods to [PhoneBlockContent].
extension PhoneBlockContentPatterns on PhoneBlockContent {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneBlockContent_Own value)?  own,TResult Function( PhoneBlockContent_Text value)?  text,TResult Function( PhoneBlockContent_Linked value)?  linked,TResult Function( PhoneBlockContent_Copy value)?  copy,TResult Function( PhoneBlockContent_Inherited value)?  inherited,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneBlockContent_Own() when own != null:
return own(_that);case PhoneBlockContent_Text() when text != null:
return text(_that);case PhoneBlockContent_Linked() when linked != null:
return linked(_that);case PhoneBlockContent_Copy() when copy != null:
return copy(_that);case PhoneBlockContent_Inherited() when inherited != null:
return inherited(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneBlockContent_Own value)  own,required TResult Function( PhoneBlockContent_Text value)  text,required TResult Function( PhoneBlockContent_Linked value)  linked,required TResult Function( PhoneBlockContent_Copy value)  copy,required TResult Function( PhoneBlockContent_Inherited value)  inherited,}){
final _that = this;
switch (_that) {
case PhoneBlockContent_Own():
return own(_that);case PhoneBlockContent_Text():
return text(_that);case PhoneBlockContent_Linked():
return linked(_that);case PhoneBlockContent_Copy():
return copy(_that);case PhoneBlockContent_Inherited():
return inherited(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneBlockContent_Own value)?  own,TResult? Function( PhoneBlockContent_Text value)?  text,TResult? Function( PhoneBlockContent_Linked value)?  linked,TResult? Function( PhoneBlockContent_Copy value)?  copy,TResult? Function( PhoneBlockContent_Inherited value)?  inherited,}){
final _that = this;
switch (_that) {
case PhoneBlockContent_Own() when own != null:
return own(_that);case PhoneBlockContent_Text() when text != null:
return text(_that);case PhoneBlockContent_Linked() when linked != null:
return linked(_that);case PhoneBlockContent_Copy() when copy != null:
return copy(_that);case PhoneBlockContent_Inherited() when inherited != null:
return inherited(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  own,TResult Function( String name,  String body,  String? from)?  text,TResult Function( String promptId)?  linked,TResult Function( String promptId,  String body,  String? from)?  copy,TResult Function( String promptId,  PhonePromptPart assignedPart)?  inherited,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneBlockContent_Own() when own != null:
return own();case PhoneBlockContent_Text() when text != null:
return text(_that.name,_that.body,_that.from);case PhoneBlockContent_Linked() when linked != null:
return linked(_that.promptId);case PhoneBlockContent_Copy() when copy != null:
return copy(_that.promptId,_that.body,_that.from);case PhoneBlockContent_Inherited() when inherited != null:
return inherited(_that.promptId,_that.assignedPart);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  own,required TResult Function( String name,  String body,  String? from)  text,required TResult Function( String promptId)  linked,required TResult Function( String promptId,  String body,  String? from)  copy,required TResult Function( String promptId,  PhonePromptPart assignedPart)  inherited,}) {final _that = this;
switch (_that) {
case PhoneBlockContent_Own():
return own();case PhoneBlockContent_Text():
return text(_that.name,_that.body,_that.from);case PhoneBlockContent_Linked():
return linked(_that.promptId);case PhoneBlockContent_Copy():
return copy(_that.promptId,_that.body,_that.from);case PhoneBlockContent_Inherited():
return inherited(_that.promptId,_that.assignedPart);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  own,TResult? Function( String name,  String body,  String? from)?  text,TResult? Function( String promptId)?  linked,TResult? Function( String promptId,  String body,  String? from)?  copy,TResult? Function( String promptId,  PhonePromptPart assignedPart)?  inherited,}) {final _that = this;
switch (_that) {
case PhoneBlockContent_Own() when own != null:
return own();case PhoneBlockContent_Text() when text != null:
return text(_that.name,_that.body,_that.from);case PhoneBlockContent_Linked() when linked != null:
return linked(_that.promptId);case PhoneBlockContent_Copy() when copy != null:
return copy(_that.promptId,_that.body,_that.from);case PhoneBlockContent_Inherited() when inherited != null:
return inherited(_that.promptId,_that.assignedPart);case _:
  return null;

}
}

}

/// @nodoc


class PhoneBlockContent_Own extends PhoneBlockContent {
  const PhoneBlockContent_Own(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBlockContent_Own);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneBlockContent.own()';
}


}




/// @nodoc


class PhoneBlockContent_Text extends PhoneBlockContent {
  const PhoneBlockContent_Text({required this.name, required this.body, this.from}): super._();
  

 final  String name;
 final  String body;
 final  String? from;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBlockContent_TextCopyWith<PhoneBlockContent_Text> get copyWith => _$PhoneBlockContent_TextCopyWithImpl<PhoneBlockContent_Text>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBlockContent_Text&&(identical(other.name, name) || other.name == name)&&(identical(other.body, body) || other.body == body)&&(identical(other.from, from) || other.from == from));
}


@override
int get hashCode => Object.hash(runtimeType,name,body,from);

@override
String toString() {
  return 'PhoneBlockContent.text(name: $name, body: $body, from: $from)';
}


}

/// @nodoc
abstract mixin class $PhoneBlockContent_TextCopyWith<$Res> implements $PhoneBlockContentCopyWith<$Res> {
  factory $PhoneBlockContent_TextCopyWith(PhoneBlockContent_Text value, $Res Function(PhoneBlockContent_Text) _then) = _$PhoneBlockContent_TextCopyWithImpl;
@useResult
$Res call({
 String name, String body, String? from
});




}
/// @nodoc
class _$PhoneBlockContent_TextCopyWithImpl<$Res>
    implements $PhoneBlockContent_TextCopyWith<$Res> {
  _$PhoneBlockContent_TextCopyWithImpl(this._self, this._then);

  final PhoneBlockContent_Text _self;
  final $Res Function(PhoneBlockContent_Text) _then;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? name = null,Object? body = null,Object? from = freezed,}) {
  return _then(PhoneBlockContent_Text(
name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,body: null == body ? _self.body : body // ignore: cast_nullable_to_non_nullable
as String,from: freezed == from ? _self.from : from // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class PhoneBlockContent_Linked extends PhoneBlockContent {
  const PhoneBlockContent_Linked({required this.promptId}): super._();
  

 final  String promptId;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBlockContent_LinkedCopyWith<PhoneBlockContent_Linked> get copyWith => _$PhoneBlockContent_LinkedCopyWithImpl<PhoneBlockContent_Linked>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBlockContent_Linked&&(identical(other.promptId, promptId) || other.promptId == promptId));
}


@override
int get hashCode => Object.hash(runtimeType,promptId);

@override
String toString() {
  return 'PhoneBlockContent.linked(promptId: $promptId)';
}


}

/// @nodoc
abstract mixin class $PhoneBlockContent_LinkedCopyWith<$Res> implements $PhoneBlockContentCopyWith<$Res> {
  factory $PhoneBlockContent_LinkedCopyWith(PhoneBlockContent_Linked value, $Res Function(PhoneBlockContent_Linked) _then) = _$PhoneBlockContent_LinkedCopyWithImpl;
@useResult
$Res call({
 String promptId
});




}
/// @nodoc
class _$PhoneBlockContent_LinkedCopyWithImpl<$Res>
    implements $PhoneBlockContent_LinkedCopyWith<$Res> {
  _$PhoneBlockContent_LinkedCopyWithImpl(this._self, this._then);

  final PhoneBlockContent_Linked _self;
  final $Res Function(PhoneBlockContent_Linked) _then;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? promptId = null,}) {
  return _then(PhoneBlockContent_Linked(
promptId: null == promptId ? _self.promptId : promptId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneBlockContent_Copy extends PhoneBlockContent {
  const PhoneBlockContent_Copy({required this.promptId, required this.body, this.from}): super._();
  

 final  String promptId;
 final  String body;
 final  String? from;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBlockContent_CopyCopyWith<PhoneBlockContent_Copy> get copyWith => _$PhoneBlockContent_CopyCopyWithImpl<PhoneBlockContent_Copy>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBlockContent_Copy&&(identical(other.promptId, promptId) || other.promptId == promptId)&&(identical(other.body, body) || other.body == body)&&(identical(other.from, from) || other.from == from));
}


@override
int get hashCode => Object.hash(runtimeType,promptId,body,from);

@override
String toString() {
  return 'PhoneBlockContent.copy(promptId: $promptId, body: $body, from: $from)';
}


}

/// @nodoc
abstract mixin class $PhoneBlockContent_CopyCopyWith<$Res> implements $PhoneBlockContentCopyWith<$Res> {
  factory $PhoneBlockContent_CopyCopyWith(PhoneBlockContent_Copy value, $Res Function(PhoneBlockContent_Copy) _then) = _$PhoneBlockContent_CopyCopyWithImpl;
@useResult
$Res call({
 String promptId, String body, String? from
});




}
/// @nodoc
class _$PhoneBlockContent_CopyCopyWithImpl<$Res>
    implements $PhoneBlockContent_CopyCopyWith<$Res> {
  _$PhoneBlockContent_CopyCopyWithImpl(this._self, this._then);

  final PhoneBlockContent_Copy _self;
  final $Res Function(PhoneBlockContent_Copy) _then;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? promptId = null,Object? body = null,Object? from = freezed,}) {
  return _then(PhoneBlockContent_Copy(
promptId: null == promptId ? _self.promptId : promptId // ignore: cast_nullable_to_non_nullable
as String,body: null == body ? _self.body : body // ignore: cast_nullable_to_non_nullable
as String,from: freezed == from ? _self.from : from // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class PhoneBlockContent_Inherited extends PhoneBlockContent {
  const PhoneBlockContent_Inherited({required this.promptId, required this.assignedPart}): super._();
  

 final  String promptId;
 final  PhonePromptPart assignedPart;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBlockContent_InheritedCopyWith<PhoneBlockContent_Inherited> get copyWith => _$PhoneBlockContent_InheritedCopyWithImpl<PhoneBlockContent_Inherited>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBlockContent_Inherited&&(identical(other.promptId, promptId) || other.promptId == promptId)&&(identical(other.assignedPart, assignedPart) || other.assignedPart == assignedPart));
}


@override
int get hashCode => Object.hash(runtimeType,promptId,assignedPart);

@override
String toString() {
  return 'PhoneBlockContent.inherited(promptId: $promptId, assignedPart: $assignedPart)';
}


}

/// @nodoc
abstract mixin class $PhoneBlockContent_InheritedCopyWith<$Res> implements $PhoneBlockContentCopyWith<$Res> {
  factory $PhoneBlockContent_InheritedCopyWith(PhoneBlockContent_Inherited value, $Res Function(PhoneBlockContent_Inherited) _then) = _$PhoneBlockContent_InheritedCopyWithImpl;
@useResult
$Res call({
 String promptId, PhonePromptPart assignedPart
});




}
/// @nodoc
class _$PhoneBlockContent_InheritedCopyWithImpl<$Res>
    implements $PhoneBlockContent_InheritedCopyWith<$Res> {
  _$PhoneBlockContent_InheritedCopyWithImpl(this._self, this._then);

  final PhoneBlockContent_Inherited _self;
  final $Res Function(PhoneBlockContent_Inherited) _then;

/// Create a copy of PhoneBlockContent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? promptId = null,Object? assignedPart = null,}) {
  return _then(PhoneBlockContent_Inherited(
promptId: null == promptId ? _self.promptId : promptId // ignore: cast_nullable_to_non_nullable
as String,assignedPart: null == assignedPart ? _self.assignedPart : assignedPart // ignore: cast_nullable_to_non_nullable
as PhonePromptPart,
  ));
}


}

/// @nodoc
mixin _$PhoneBrowserUpdate {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBrowserUpdate);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneBrowserUpdate()';
}


}

/// @nodoc
class $PhoneBrowserUpdateCopyWith<$Res>  {
$PhoneBrowserUpdateCopyWith(PhoneBrowserUpdate _, $Res Function(PhoneBrowserUpdate) __);
}


/// Adds pattern-matching-related methods to [PhoneBrowserUpdate].
extension PhoneBrowserUpdatePatterns on PhoneBrowserUpdate {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneBrowserUpdate_View value)?  view,TResult Function( PhoneBrowserUpdate_Frame value)?  frame,TResult Function( PhoneBrowserUpdate_Audio value)?  audio,TResult Function( PhoneBrowserUpdate_Live value)?  live,TResult Function( PhoneBrowserUpdate_Gap value)?  gap,TResult Function( PhoneBrowserUpdate_Error value)?  error,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneBrowserUpdate_View() when view != null:
return view(_that);case PhoneBrowserUpdate_Frame() when frame != null:
return frame(_that);case PhoneBrowserUpdate_Audio() when audio != null:
return audio(_that);case PhoneBrowserUpdate_Live() when live != null:
return live(_that);case PhoneBrowserUpdate_Gap() when gap != null:
return gap(_that);case PhoneBrowserUpdate_Error() when error != null:
return error(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneBrowserUpdate_View value)  view,required TResult Function( PhoneBrowserUpdate_Frame value)  frame,required TResult Function( PhoneBrowserUpdate_Audio value)  audio,required TResult Function( PhoneBrowserUpdate_Live value)  live,required TResult Function( PhoneBrowserUpdate_Gap value)  gap,required TResult Function( PhoneBrowserUpdate_Error value)  error,}){
final _that = this;
switch (_that) {
case PhoneBrowserUpdate_View():
return view(_that);case PhoneBrowserUpdate_Frame():
return frame(_that);case PhoneBrowserUpdate_Audio():
return audio(_that);case PhoneBrowserUpdate_Live():
return live(_that);case PhoneBrowserUpdate_Gap():
return gap(_that);case PhoneBrowserUpdate_Error():
return error(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneBrowserUpdate_View value)?  view,TResult? Function( PhoneBrowserUpdate_Frame value)?  frame,TResult? Function( PhoneBrowserUpdate_Audio value)?  audio,TResult? Function( PhoneBrowserUpdate_Live value)?  live,TResult? Function( PhoneBrowserUpdate_Gap value)?  gap,TResult? Function( PhoneBrowserUpdate_Error value)?  error,}){
final _that = this;
switch (_that) {
case PhoneBrowserUpdate_View() when view != null:
return view(_that);case PhoneBrowserUpdate_Frame() when frame != null:
return frame(_that);case PhoneBrowserUpdate_Audio() when audio != null:
return audio(_that);case PhoneBrowserUpdate_Live() when live != null:
return live(_that);case PhoneBrowserUpdate_Gap() when gap != null:
return gap(_that);case PhoneBrowserUpdate_Error() when error != null:
return error(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( PhoneBrowserView view)?  view,TResult Function( int tab,  String data,  int width,  int height,  bool replayed)?  frame,TResult Function( String data,  int sampleRate,  int channels)?  audio,TResult Function( int width,  int height,  int above,  int below,  String decoder,  bool hardware)?  live,TResult Function()?  gap,TResult Function( String message)?  error,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneBrowserUpdate_View() when view != null:
return view(_that.view);case PhoneBrowserUpdate_Frame() when frame != null:
return frame(_that.tab,_that.data,_that.width,_that.height,_that.replayed);case PhoneBrowserUpdate_Audio() when audio != null:
return audio(_that.data,_that.sampleRate,_that.channels);case PhoneBrowserUpdate_Live() when live != null:
return live(_that.width,_that.height,_that.above,_that.below,_that.decoder,_that.hardware);case PhoneBrowserUpdate_Gap() when gap != null:
return gap();case PhoneBrowserUpdate_Error() when error != null:
return error(_that.message);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( PhoneBrowserView view)  view,required TResult Function( int tab,  String data,  int width,  int height,  bool replayed)  frame,required TResult Function( String data,  int sampleRate,  int channels)  audio,required TResult Function( int width,  int height,  int above,  int below,  String decoder,  bool hardware)  live,required TResult Function()  gap,required TResult Function( String message)  error,}) {final _that = this;
switch (_that) {
case PhoneBrowserUpdate_View():
return view(_that.view);case PhoneBrowserUpdate_Frame():
return frame(_that.tab,_that.data,_that.width,_that.height,_that.replayed);case PhoneBrowserUpdate_Audio():
return audio(_that.data,_that.sampleRate,_that.channels);case PhoneBrowserUpdate_Live():
return live(_that.width,_that.height,_that.above,_that.below,_that.decoder,_that.hardware);case PhoneBrowserUpdate_Gap():
return gap();case PhoneBrowserUpdate_Error():
return error(_that.message);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( PhoneBrowserView view)?  view,TResult? Function( int tab,  String data,  int width,  int height,  bool replayed)?  frame,TResult? Function( String data,  int sampleRate,  int channels)?  audio,TResult? Function( int width,  int height,  int above,  int below,  String decoder,  bool hardware)?  live,TResult? Function()?  gap,TResult? Function( String message)?  error,}) {final _that = this;
switch (_that) {
case PhoneBrowserUpdate_View() when view != null:
return view(_that.view);case PhoneBrowserUpdate_Frame() when frame != null:
return frame(_that.tab,_that.data,_that.width,_that.height,_that.replayed);case PhoneBrowserUpdate_Audio() when audio != null:
return audio(_that.data,_that.sampleRate,_that.channels);case PhoneBrowserUpdate_Live() when live != null:
return live(_that.width,_that.height,_that.above,_that.below,_that.decoder,_that.hardware);case PhoneBrowserUpdate_Gap() when gap != null:
return gap();case PhoneBrowserUpdate_Error() when error != null:
return error(_that.message);case _:
  return null;

}
}

}

/// @nodoc


class PhoneBrowserUpdate_View extends PhoneBrowserUpdate {
  const PhoneBrowserUpdate_View({required this.view}): super._();
  

 final  PhoneBrowserView view;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBrowserUpdate_ViewCopyWith<PhoneBrowserUpdate_View> get copyWith => _$PhoneBrowserUpdate_ViewCopyWithImpl<PhoneBrowserUpdate_View>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBrowserUpdate_View&&(identical(other.view, view) || other.view == view));
}


@override
int get hashCode => Object.hash(runtimeType,view);

@override
String toString() {
  return 'PhoneBrowserUpdate.view(view: $view)';
}


}

/// @nodoc
abstract mixin class $PhoneBrowserUpdate_ViewCopyWith<$Res> implements $PhoneBrowserUpdateCopyWith<$Res> {
  factory $PhoneBrowserUpdate_ViewCopyWith(PhoneBrowserUpdate_View value, $Res Function(PhoneBrowserUpdate_View) _then) = _$PhoneBrowserUpdate_ViewCopyWithImpl;
@useResult
$Res call({
 PhoneBrowserView view
});




}
/// @nodoc
class _$PhoneBrowserUpdate_ViewCopyWithImpl<$Res>
    implements $PhoneBrowserUpdate_ViewCopyWith<$Res> {
  _$PhoneBrowserUpdate_ViewCopyWithImpl(this._self, this._then);

  final PhoneBrowserUpdate_View _self;
  final $Res Function(PhoneBrowserUpdate_View) _then;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? view = null,}) {
  return _then(PhoneBrowserUpdate_View(
view: null == view ? _self.view : view // ignore: cast_nullable_to_non_nullable
as PhoneBrowserView,
  ));
}


}

/// @nodoc


class PhoneBrowserUpdate_Frame extends PhoneBrowserUpdate {
  const PhoneBrowserUpdate_Frame({required this.tab, required this.data, required this.width, required this.height, required this.replayed}): super._();
  

 final  int tab;
 final  String data;
 final  int width;
 final  int height;
 final  bool replayed;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBrowserUpdate_FrameCopyWith<PhoneBrowserUpdate_Frame> get copyWith => _$PhoneBrowserUpdate_FrameCopyWithImpl<PhoneBrowserUpdate_Frame>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBrowserUpdate_Frame&&(identical(other.tab, tab) || other.tab == tab)&&(identical(other.data, data) || other.data == data)&&(identical(other.width, width) || other.width == width)&&(identical(other.height, height) || other.height == height)&&(identical(other.replayed, replayed) || other.replayed == replayed));
}


@override
int get hashCode => Object.hash(runtimeType,tab,data,width,height,replayed);

@override
String toString() {
  return 'PhoneBrowserUpdate.frame(tab: $tab, data: $data, width: $width, height: $height, replayed: $replayed)';
}


}

/// @nodoc
abstract mixin class $PhoneBrowserUpdate_FrameCopyWith<$Res> implements $PhoneBrowserUpdateCopyWith<$Res> {
  factory $PhoneBrowserUpdate_FrameCopyWith(PhoneBrowserUpdate_Frame value, $Res Function(PhoneBrowserUpdate_Frame) _then) = _$PhoneBrowserUpdate_FrameCopyWithImpl;
@useResult
$Res call({
 int tab, String data, int width, int height, bool replayed
});




}
/// @nodoc
class _$PhoneBrowserUpdate_FrameCopyWithImpl<$Res>
    implements $PhoneBrowserUpdate_FrameCopyWith<$Res> {
  _$PhoneBrowserUpdate_FrameCopyWithImpl(this._self, this._then);

  final PhoneBrowserUpdate_Frame _self;
  final $Res Function(PhoneBrowserUpdate_Frame) _then;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? tab = null,Object? data = null,Object? width = null,Object? height = null,Object? replayed = null,}) {
  return _then(PhoneBrowserUpdate_Frame(
tab: null == tab ? _self.tab : tab // ignore: cast_nullable_to_non_nullable
as int,data: null == data ? _self.data : data // ignore: cast_nullable_to_non_nullable
as String,width: null == width ? _self.width : width // ignore: cast_nullable_to_non_nullable
as int,height: null == height ? _self.height : height // ignore: cast_nullable_to_non_nullable
as int,replayed: null == replayed ? _self.replayed : replayed // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class PhoneBrowserUpdate_Audio extends PhoneBrowserUpdate {
  const PhoneBrowserUpdate_Audio({required this.data, required this.sampleRate, required this.channels}): super._();
  

 final  String data;
 final  int sampleRate;
 final  int channels;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBrowserUpdate_AudioCopyWith<PhoneBrowserUpdate_Audio> get copyWith => _$PhoneBrowserUpdate_AudioCopyWithImpl<PhoneBrowserUpdate_Audio>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBrowserUpdate_Audio&&(identical(other.data, data) || other.data == data)&&(identical(other.sampleRate, sampleRate) || other.sampleRate == sampleRate)&&(identical(other.channels, channels) || other.channels == channels));
}


@override
int get hashCode => Object.hash(runtimeType,data,sampleRate,channels);

@override
String toString() {
  return 'PhoneBrowserUpdate.audio(data: $data, sampleRate: $sampleRate, channels: $channels)';
}


}

/// @nodoc
abstract mixin class $PhoneBrowserUpdate_AudioCopyWith<$Res> implements $PhoneBrowserUpdateCopyWith<$Res> {
  factory $PhoneBrowserUpdate_AudioCopyWith(PhoneBrowserUpdate_Audio value, $Res Function(PhoneBrowserUpdate_Audio) _then) = _$PhoneBrowserUpdate_AudioCopyWithImpl;
@useResult
$Res call({
 String data, int sampleRate, int channels
});




}
/// @nodoc
class _$PhoneBrowserUpdate_AudioCopyWithImpl<$Res>
    implements $PhoneBrowserUpdate_AudioCopyWith<$Res> {
  _$PhoneBrowserUpdate_AudioCopyWithImpl(this._self, this._then);

  final PhoneBrowserUpdate_Audio _self;
  final $Res Function(PhoneBrowserUpdate_Audio) _then;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? data = null,Object? sampleRate = null,Object? channels = null,}) {
  return _then(PhoneBrowserUpdate_Audio(
data: null == data ? _self.data : data // ignore: cast_nullable_to_non_nullable
as String,sampleRate: null == sampleRate ? _self.sampleRate : sampleRate // ignore: cast_nullable_to_non_nullable
as int,channels: null == channels ? _self.channels : channels // ignore: cast_nullable_to_non_nullable
as int,
  ));
}


}

/// @nodoc


class PhoneBrowserUpdate_Live extends PhoneBrowserUpdate {
  const PhoneBrowserUpdate_Live({required this.width, required this.height, required this.above, required this.below, required this.decoder, required this.hardware}): super._();
  

 final  int width;
 final  int height;
 final  int above;
 final  int below;
/// "mediacodec", "videotoolbox", "openh264" and such.
 final  String decoder;
 final  bool hardware;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBrowserUpdate_LiveCopyWith<PhoneBrowserUpdate_Live> get copyWith => _$PhoneBrowserUpdate_LiveCopyWithImpl<PhoneBrowserUpdate_Live>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBrowserUpdate_Live&&(identical(other.width, width) || other.width == width)&&(identical(other.height, height) || other.height == height)&&(identical(other.above, above) || other.above == above)&&(identical(other.below, below) || other.below == below)&&(identical(other.decoder, decoder) || other.decoder == decoder)&&(identical(other.hardware, hardware) || other.hardware == hardware));
}


@override
int get hashCode => Object.hash(runtimeType,width,height,above,below,decoder,hardware);

@override
String toString() {
  return 'PhoneBrowserUpdate.live(width: $width, height: $height, above: $above, below: $below, decoder: $decoder, hardware: $hardware)';
}


}

/// @nodoc
abstract mixin class $PhoneBrowserUpdate_LiveCopyWith<$Res> implements $PhoneBrowserUpdateCopyWith<$Res> {
  factory $PhoneBrowserUpdate_LiveCopyWith(PhoneBrowserUpdate_Live value, $Res Function(PhoneBrowserUpdate_Live) _then) = _$PhoneBrowserUpdate_LiveCopyWithImpl;
@useResult
$Res call({
 int width, int height, int above, int below, String decoder, bool hardware
});




}
/// @nodoc
class _$PhoneBrowserUpdate_LiveCopyWithImpl<$Res>
    implements $PhoneBrowserUpdate_LiveCopyWith<$Res> {
  _$PhoneBrowserUpdate_LiveCopyWithImpl(this._self, this._then);

  final PhoneBrowserUpdate_Live _self;
  final $Res Function(PhoneBrowserUpdate_Live) _then;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? width = null,Object? height = null,Object? above = null,Object? below = null,Object? decoder = null,Object? hardware = null,}) {
  return _then(PhoneBrowserUpdate_Live(
width: null == width ? _self.width : width // ignore: cast_nullable_to_non_nullable
as int,height: null == height ? _self.height : height // ignore: cast_nullable_to_non_nullable
as int,above: null == above ? _self.above : above // ignore: cast_nullable_to_non_nullable
as int,below: null == below ? _self.below : below // ignore: cast_nullable_to_non_nullable
as int,decoder: null == decoder ? _self.decoder : decoder // ignore: cast_nullable_to_non_nullable
as String,hardware: null == hardware ? _self.hardware : hardware // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class PhoneBrowserUpdate_Gap extends PhoneBrowserUpdate {
  const PhoneBrowserUpdate_Gap(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBrowserUpdate_Gap);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneBrowserUpdate.gap()';
}


}




/// @nodoc


class PhoneBrowserUpdate_Error extends PhoneBrowserUpdate {
  const PhoneBrowserUpdate_Error({required this.message}): super._();
  

 final  String message;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneBrowserUpdate_ErrorCopyWith<PhoneBrowserUpdate_Error> get copyWith => _$PhoneBrowserUpdate_ErrorCopyWithImpl<PhoneBrowserUpdate_Error>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneBrowserUpdate_Error&&(identical(other.message, message) || other.message == message));
}


@override
int get hashCode => Object.hash(runtimeType,message);

@override
String toString() {
  return 'PhoneBrowserUpdate.error(message: $message)';
}


}

/// @nodoc
abstract mixin class $PhoneBrowserUpdate_ErrorCopyWith<$Res> implements $PhoneBrowserUpdateCopyWith<$Res> {
  factory $PhoneBrowserUpdate_ErrorCopyWith(PhoneBrowserUpdate_Error value, $Res Function(PhoneBrowserUpdate_Error) _then) = _$PhoneBrowserUpdate_ErrorCopyWithImpl;
@useResult
$Res call({
 String message
});




}
/// @nodoc
class _$PhoneBrowserUpdate_ErrorCopyWithImpl<$Res>
    implements $PhoneBrowserUpdate_ErrorCopyWith<$Res> {
  _$PhoneBrowserUpdate_ErrorCopyWithImpl(this._self, this._then);

  final PhoneBrowserUpdate_Error _self;
  final $Res Function(PhoneBrowserUpdate_Error) _then;

/// Create a copy of PhoneBrowserUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? message = null,}) {
  return _then(PhoneBrowserUpdate_Error(
message: null == message ? _self.message : message // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$PhoneDesktopAction {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneDesktopAction()';
}


}

/// @nodoc
class $PhoneDesktopActionCopyWith<$Res>  {
$PhoneDesktopActionCopyWith(PhoneDesktopAction _, $Res Function(PhoneDesktopAction) __);
}


/// Adds pattern-matching-related methods to [PhoneDesktopAction].
extension PhoneDesktopActionPatterns on PhoneDesktopAction {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneDesktopAction_Start value)?  start,TResult Function( PhoneDesktopAction_View value)?  view,TResult Function( PhoneDesktopAction_Take value)?  take,TResult Function( PhoneDesktopAction_Release value)?  release,TResult Function( PhoneDesktopAction_Frame value)?  frame,TResult Function( PhoneDesktopAction_Click value)?  click,TResult Function( PhoneDesktopAction_Type value)?  type,TResult Function( PhoneDesktopAction_Press value)?  press,TResult Function( PhoneDesktopAction_Stop value)?  stop,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneDesktopAction_Start() when start != null:
return start(_that);case PhoneDesktopAction_View() when view != null:
return view(_that);case PhoneDesktopAction_Take() when take != null:
return take(_that);case PhoneDesktopAction_Release() when release != null:
return release(_that);case PhoneDesktopAction_Frame() when frame != null:
return frame(_that);case PhoneDesktopAction_Click() when click != null:
return click(_that);case PhoneDesktopAction_Type() when type != null:
return type(_that);case PhoneDesktopAction_Press() when press != null:
return press(_that);case PhoneDesktopAction_Stop() when stop != null:
return stop(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneDesktopAction_Start value)  start,required TResult Function( PhoneDesktopAction_View value)  view,required TResult Function( PhoneDesktopAction_Take value)  take,required TResult Function( PhoneDesktopAction_Release value)  release,required TResult Function( PhoneDesktopAction_Frame value)  frame,required TResult Function( PhoneDesktopAction_Click value)  click,required TResult Function( PhoneDesktopAction_Type value)  type,required TResult Function( PhoneDesktopAction_Press value)  press,required TResult Function( PhoneDesktopAction_Stop value)  stop,}){
final _that = this;
switch (_that) {
case PhoneDesktopAction_Start():
return start(_that);case PhoneDesktopAction_View():
return view(_that);case PhoneDesktopAction_Take():
return take(_that);case PhoneDesktopAction_Release():
return release(_that);case PhoneDesktopAction_Frame():
return frame(_that);case PhoneDesktopAction_Click():
return click(_that);case PhoneDesktopAction_Type():
return type(_that);case PhoneDesktopAction_Press():
return press(_that);case PhoneDesktopAction_Stop():
return stop(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneDesktopAction_Start value)?  start,TResult? Function( PhoneDesktopAction_View value)?  view,TResult? Function( PhoneDesktopAction_Take value)?  take,TResult? Function( PhoneDesktopAction_Release value)?  release,TResult? Function( PhoneDesktopAction_Frame value)?  frame,TResult? Function( PhoneDesktopAction_Click value)?  click,TResult? Function( PhoneDesktopAction_Type value)?  type,TResult? Function( PhoneDesktopAction_Press value)?  press,TResult? Function( PhoneDesktopAction_Stop value)?  stop,}){
final _that = this;
switch (_that) {
case PhoneDesktopAction_Start() when start != null:
return start(_that);case PhoneDesktopAction_View() when view != null:
return view(_that);case PhoneDesktopAction_Take() when take != null:
return take(_that);case PhoneDesktopAction_Release() when release != null:
return release(_that);case PhoneDesktopAction_Frame() when frame != null:
return frame(_that);case PhoneDesktopAction_Click() when click != null:
return click(_that);case PhoneDesktopAction_Type() when type != null:
return type(_that);case PhoneDesktopAction_Press() when press != null:
return press(_that);case PhoneDesktopAction_Stop() when stop != null:
return stop(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  start,TResult Function()?  view,TResult Function( String sessionId)?  take,TResult Function( String sessionId,  String lease)?  release,TResult Function( String sessionId)?  frame,TResult Function( String sessionId,  String lease,  int x,  int y)?  click,TResult Function( String sessionId,  String lease,  String text)?  type,TResult Function( String sessionId,  String lease,  PhoneDesktopKey key)?  press,TResult Function( String sessionId)?  stop,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneDesktopAction_Start() when start != null:
return start();case PhoneDesktopAction_View() when view != null:
return view();case PhoneDesktopAction_Take() when take != null:
return take(_that.sessionId);case PhoneDesktopAction_Release() when release != null:
return release(_that.sessionId,_that.lease);case PhoneDesktopAction_Frame() when frame != null:
return frame(_that.sessionId);case PhoneDesktopAction_Click() when click != null:
return click(_that.sessionId,_that.lease,_that.x,_that.y);case PhoneDesktopAction_Type() when type != null:
return type(_that.sessionId,_that.lease,_that.text);case PhoneDesktopAction_Press() when press != null:
return press(_that.sessionId,_that.lease,_that.key);case PhoneDesktopAction_Stop() when stop != null:
return stop(_that.sessionId);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  start,required TResult Function()  view,required TResult Function( String sessionId)  take,required TResult Function( String sessionId,  String lease)  release,required TResult Function( String sessionId)  frame,required TResult Function( String sessionId,  String lease,  int x,  int y)  click,required TResult Function( String sessionId,  String lease,  String text)  type,required TResult Function( String sessionId,  String lease,  PhoneDesktopKey key)  press,required TResult Function( String sessionId)  stop,}) {final _that = this;
switch (_that) {
case PhoneDesktopAction_Start():
return start();case PhoneDesktopAction_View():
return view();case PhoneDesktopAction_Take():
return take(_that.sessionId);case PhoneDesktopAction_Release():
return release(_that.sessionId,_that.lease);case PhoneDesktopAction_Frame():
return frame(_that.sessionId);case PhoneDesktopAction_Click():
return click(_that.sessionId,_that.lease,_that.x,_that.y);case PhoneDesktopAction_Type():
return type(_that.sessionId,_that.lease,_that.text);case PhoneDesktopAction_Press():
return press(_that.sessionId,_that.lease,_that.key);case PhoneDesktopAction_Stop():
return stop(_that.sessionId);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  start,TResult? Function()?  view,TResult? Function( String sessionId)?  take,TResult? Function( String sessionId,  String lease)?  release,TResult? Function( String sessionId)?  frame,TResult? Function( String sessionId,  String lease,  int x,  int y)?  click,TResult? Function( String sessionId,  String lease,  String text)?  type,TResult? Function( String sessionId,  String lease,  PhoneDesktopKey key)?  press,TResult? Function( String sessionId)?  stop,}) {final _that = this;
switch (_that) {
case PhoneDesktopAction_Start() when start != null:
return start();case PhoneDesktopAction_View() when view != null:
return view();case PhoneDesktopAction_Take() when take != null:
return take(_that.sessionId);case PhoneDesktopAction_Release() when release != null:
return release(_that.sessionId,_that.lease);case PhoneDesktopAction_Frame() when frame != null:
return frame(_that.sessionId);case PhoneDesktopAction_Click() when click != null:
return click(_that.sessionId,_that.lease,_that.x,_that.y);case PhoneDesktopAction_Type() when type != null:
return type(_that.sessionId,_that.lease,_that.text);case PhoneDesktopAction_Press() when press != null:
return press(_that.sessionId,_that.lease,_that.key);case PhoneDesktopAction_Stop() when stop != null:
return stop(_that.sessionId);case _:
  return null;

}
}

}

/// @nodoc


class PhoneDesktopAction_Start extends PhoneDesktopAction {
  const PhoneDesktopAction_Start(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Start);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneDesktopAction.start()';
}


}




/// @nodoc


class PhoneDesktopAction_View extends PhoneDesktopAction {
  const PhoneDesktopAction_View(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_View);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneDesktopAction.view()';
}


}




/// @nodoc


class PhoneDesktopAction_Take extends PhoneDesktopAction {
  const PhoneDesktopAction_Take({required this.sessionId}): super._();
  

 final  String sessionId;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneDesktopAction_TakeCopyWith<PhoneDesktopAction_Take> get copyWith => _$PhoneDesktopAction_TakeCopyWithImpl<PhoneDesktopAction_Take>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Take&&(identical(other.sessionId, sessionId) || other.sessionId == sessionId));
}


@override
int get hashCode => Object.hash(runtimeType,sessionId);

@override
String toString() {
  return 'PhoneDesktopAction.take(sessionId: $sessionId)';
}


}

/// @nodoc
abstract mixin class $PhoneDesktopAction_TakeCopyWith<$Res> implements $PhoneDesktopActionCopyWith<$Res> {
  factory $PhoneDesktopAction_TakeCopyWith(PhoneDesktopAction_Take value, $Res Function(PhoneDesktopAction_Take) _then) = _$PhoneDesktopAction_TakeCopyWithImpl;
@useResult
$Res call({
 String sessionId
});




}
/// @nodoc
class _$PhoneDesktopAction_TakeCopyWithImpl<$Res>
    implements $PhoneDesktopAction_TakeCopyWith<$Res> {
  _$PhoneDesktopAction_TakeCopyWithImpl(this._self, this._then);

  final PhoneDesktopAction_Take _self;
  final $Res Function(PhoneDesktopAction_Take) _then;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? sessionId = null,}) {
  return _then(PhoneDesktopAction_Take(
sessionId: null == sessionId ? _self.sessionId : sessionId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneDesktopAction_Release extends PhoneDesktopAction {
  const PhoneDesktopAction_Release({required this.sessionId, required this.lease}): super._();
  

 final  String sessionId;
 final  String lease;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneDesktopAction_ReleaseCopyWith<PhoneDesktopAction_Release> get copyWith => _$PhoneDesktopAction_ReleaseCopyWithImpl<PhoneDesktopAction_Release>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Release&&(identical(other.sessionId, sessionId) || other.sessionId == sessionId)&&(identical(other.lease, lease) || other.lease == lease));
}


@override
int get hashCode => Object.hash(runtimeType,sessionId,lease);

@override
String toString() {
  return 'PhoneDesktopAction.release(sessionId: $sessionId, lease: $lease)';
}


}

/// @nodoc
abstract mixin class $PhoneDesktopAction_ReleaseCopyWith<$Res> implements $PhoneDesktopActionCopyWith<$Res> {
  factory $PhoneDesktopAction_ReleaseCopyWith(PhoneDesktopAction_Release value, $Res Function(PhoneDesktopAction_Release) _then) = _$PhoneDesktopAction_ReleaseCopyWithImpl;
@useResult
$Res call({
 String sessionId, String lease
});




}
/// @nodoc
class _$PhoneDesktopAction_ReleaseCopyWithImpl<$Res>
    implements $PhoneDesktopAction_ReleaseCopyWith<$Res> {
  _$PhoneDesktopAction_ReleaseCopyWithImpl(this._self, this._then);

  final PhoneDesktopAction_Release _self;
  final $Res Function(PhoneDesktopAction_Release) _then;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? sessionId = null,Object? lease = null,}) {
  return _then(PhoneDesktopAction_Release(
sessionId: null == sessionId ? _self.sessionId : sessionId // ignore: cast_nullable_to_non_nullable
as String,lease: null == lease ? _self.lease : lease // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneDesktopAction_Frame extends PhoneDesktopAction {
  const PhoneDesktopAction_Frame({required this.sessionId}): super._();
  

 final  String sessionId;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneDesktopAction_FrameCopyWith<PhoneDesktopAction_Frame> get copyWith => _$PhoneDesktopAction_FrameCopyWithImpl<PhoneDesktopAction_Frame>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Frame&&(identical(other.sessionId, sessionId) || other.sessionId == sessionId));
}


@override
int get hashCode => Object.hash(runtimeType,sessionId);

@override
String toString() {
  return 'PhoneDesktopAction.frame(sessionId: $sessionId)';
}


}

/// @nodoc
abstract mixin class $PhoneDesktopAction_FrameCopyWith<$Res> implements $PhoneDesktopActionCopyWith<$Res> {
  factory $PhoneDesktopAction_FrameCopyWith(PhoneDesktopAction_Frame value, $Res Function(PhoneDesktopAction_Frame) _then) = _$PhoneDesktopAction_FrameCopyWithImpl;
@useResult
$Res call({
 String sessionId
});




}
/// @nodoc
class _$PhoneDesktopAction_FrameCopyWithImpl<$Res>
    implements $PhoneDesktopAction_FrameCopyWith<$Res> {
  _$PhoneDesktopAction_FrameCopyWithImpl(this._self, this._then);

  final PhoneDesktopAction_Frame _self;
  final $Res Function(PhoneDesktopAction_Frame) _then;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? sessionId = null,}) {
  return _then(PhoneDesktopAction_Frame(
sessionId: null == sessionId ? _self.sessionId : sessionId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneDesktopAction_Click extends PhoneDesktopAction {
  const PhoneDesktopAction_Click({required this.sessionId, required this.lease, required this.x, required this.y}): super._();
  

 final  String sessionId;
 final  String lease;
 final  int x;
 final  int y;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneDesktopAction_ClickCopyWith<PhoneDesktopAction_Click> get copyWith => _$PhoneDesktopAction_ClickCopyWithImpl<PhoneDesktopAction_Click>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Click&&(identical(other.sessionId, sessionId) || other.sessionId == sessionId)&&(identical(other.lease, lease) || other.lease == lease)&&(identical(other.x, x) || other.x == x)&&(identical(other.y, y) || other.y == y));
}


@override
int get hashCode => Object.hash(runtimeType,sessionId,lease,x,y);

@override
String toString() {
  return 'PhoneDesktopAction.click(sessionId: $sessionId, lease: $lease, x: $x, y: $y)';
}


}

/// @nodoc
abstract mixin class $PhoneDesktopAction_ClickCopyWith<$Res> implements $PhoneDesktopActionCopyWith<$Res> {
  factory $PhoneDesktopAction_ClickCopyWith(PhoneDesktopAction_Click value, $Res Function(PhoneDesktopAction_Click) _then) = _$PhoneDesktopAction_ClickCopyWithImpl;
@useResult
$Res call({
 String sessionId, String lease, int x, int y
});




}
/// @nodoc
class _$PhoneDesktopAction_ClickCopyWithImpl<$Res>
    implements $PhoneDesktopAction_ClickCopyWith<$Res> {
  _$PhoneDesktopAction_ClickCopyWithImpl(this._self, this._then);

  final PhoneDesktopAction_Click _self;
  final $Res Function(PhoneDesktopAction_Click) _then;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? sessionId = null,Object? lease = null,Object? x = null,Object? y = null,}) {
  return _then(PhoneDesktopAction_Click(
sessionId: null == sessionId ? _self.sessionId : sessionId // ignore: cast_nullable_to_non_nullable
as String,lease: null == lease ? _self.lease : lease // ignore: cast_nullable_to_non_nullable
as String,x: null == x ? _self.x : x // ignore: cast_nullable_to_non_nullable
as int,y: null == y ? _self.y : y // ignore: cast_nullable_to_non_nullable
as int,
  ));
}


}

/// @nodoc


class PhoneDesktopAction_Type extends PhoneDesktopAction {
  const PhoneDesktopAction_Type({required this.sessionId, required this.lease, required this.text}): super._();
  

 final  String sessionId;
 final  String lease;
 final  String text;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneDesktopAction_TypeCopyWith<PhoneDesktopAction_Type> get copyWith => _$PhoneDesktopAction_TypeCopyWithImpl<PhoneDesktopAction_Type>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Type&&(identical(other.sessionId, sessionId) || other.sessionId == sessionId)&&(identical(other.lease, lease) || other.lease == lease)&&(identical(other.text, text) || other.text == text));
}


@override
int get hashCode => Object.hash(runtimeType,sessionId,lease,text);

@override
String toString() {
  return 'PhoneDesktopAction.type(sessionId: $sessionId, lease: $lease, text: $text)';
}


}

/// @nodoc
abstract mixin class $PhoneDesktopAction_TypeCopyWith<$Res> implements $PhoneDesktopActionCopyWith<$Res> {
  factory $PhoneDesktopAction_TypeCopyWith(PhoneDesktopAction_Type value, $Res Function(PhoneDesktopAction_Type) _then) = _$PhoneDesktopAction_TypeCopyWithImpl;
@useResult
$Res call({
 String sessionId, String lease, String text
});




}
/// @nodoc
class _$PhoneDesktopAction_TypeCopyWithImpl<$Res>
    implements $PhoneDesktopAction_TypeCopyWith<$Res> {
  _$PhoneDesktopAction_TypeCopyWithImpl(this._self, this._then);

  final PhoneDesktopAction_Type _self;
  final $Res Function(PhoneDesktopAction_Type) _then;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? sessionId = null,Object? lease = null,Object? text = null,}) {
  return _then(PhoneDesktopAction_Type(
sessionId: null == sessionId ? _self.sessionId : sessionId // ignore: cast_nullable_to_non_nullable
as String,lease: null == lease ? _self.lease : lease // ignore: cast_nullable_to_non_nullable
as String,text: null == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneDesktopAction_Press extends PhoneDesktopAction {
  const PhoneDesktopAction_Press({required this.sessionId, required this.lease, required this.key}): super._();
  

 final  String sessionId;
 final  String lease;
 final  PhoneDesktopKey key;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneDesktopAction_PressCopyWith<PhoneDesktopAction_Press> get copyWith => _$PhoneDesktopAction_PressCopyWithImpl<PhoneDesktopAction_Press>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Press&&(identical(other.sessionId, sessionId) || other.sessionId == sessionId)&&(identical(other.lease, lease) || other.lease == lease)&&(identical(other.key, key) || other.key == key));
}


@override
int get hashCode => Object.hash(runtimeType,sessionId,lease,key);

@override
String toString() {
  return 'PhoneDesktopAction.press(sessionId: $sessionId, lease: $lease, key: $key)';
}


}

/// @nodoc
abstract mixin class $PhoneDesktopAction_PressCopyWith<$Res> implements $PhoneDesktopActionCopyWith<$Res> {
  factory $PhoneDesktopAction_PressCopyWith(PhoneDesktopAction_Press value, $Res Function(PhoneDesktopAction_Press) _then) = _$PhoneDesktopAction_PressCopyWithImpl;
@useResult
$Res call({
 String sessionId, String lease, PhoneDesktopKey key
});




}
/// @nodoc
class _$PhoneDesktopAction_PressCopyWithImpl<$Res>
    implements $PhoneDesktopAction_PressCopyWith<$Res> {
  _$PhoneDesktopAction_PressCopyWithImpl(this._self, this._then);

  final PhoneDesktopAction_Press _self;
  final $Res Function(PhoneDesktopAction_Press) _then;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? sessionId = null,Object? lease = null,Object? key = null,}) {
  return _then(PhoneDesktopAction_Press(
sessionId: null == sessionId ? _self.sessionId : sessionId // ignore: cast_nullable_to_non_nullable
as String,lease: null == lease ? _self.lease : lease // ignore: cast_nullable_to_non_nullable
as String,key: null == key ? _self.key : key // ignore: cast_nullable_to_non_nullable
as PhoneDesktopKey,
  ));
}


}

/// @nodoc


class PhoneDesktopAction_Stop extends PhoneDesktopAction {
  const PhoneDesktopAction_Stop({required this.sessionId}): super._();
  

 final  String sessionId;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneDesktopAction_StopCopyWith<PhoneDesktopAction_Stop> get copyWith => _$PhoneDesktopAction_StopCopyWithImpl<PhoneDesktopAction_Stop>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneDesktopAction_Stop&&(identical(other.sessionId, sessionId) || other.sessionId == sessionId));
}


@override
int get hashCode => Object.hash(runtimeType,sessionId);

@override
String toString() {
  return 'PhoneDesktopAction.stop(sessionId: $sessionId)';
}


}

/// @nodoc
abstract mixin class $PhoneDesktopAction_StopCopyWith<$Res> implements $PhoneDesktopActionCopyWith<$Res> {
  factory $PhoneDesktopAction_StopCopyWith(PhoneDesktopAction_Stop value, $Res Function(PhoneDesktopAction_Stop) _then) = _$PhoneDesktopAction_StopCopyWithImpl;
@useResult
$Res call({
 String sessionId
});




}
/// @nodoc
class _$PhoneDesktopAction_StopCopyWithImpl<$Res>
    implements $PhoneDesktopAction_StopCopyWith<$Res> {
  _$PhoneDesktopAction_StopCopyWithImpl(this._self, this._then);

  final PhoneDesktopAction_Stop _self;
  final $Res Function(PhoneDesktopAction_Stop) _then;

/// Create a copy of PhoneDesktopAction
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? sessionId = null,}) {
  return _then(PhoneDesktopAction_Stop(
sessionId: null == sessionId ? _self.sessionId : sessionId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$PhoneJobOutputUpdate {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneJobOutputUpdate);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneJobOutputUpdate()';
}


}

/// @nodoc
class $PhoneJobOutputUpdateCopyWith<$Res>  {
$PhoneJobOutputUpdateCopyWith(PhoneJobOutputUpdate _, $Res Function(PhoneJobOutputUpdate) __);
}


/// Adds pattern-matching-related methods to [PhoneJobOutputUpdate].
extension PhoneJobOutputUpdatePatterns on PhoneJobOutputUpdate {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneJobOutputUpdate_Output value)?  output,TResult Function( PhoneJobOutputUpdate_Error value)?  error,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneJobOutputUpdate_Output() when output != null:
return output(_that);case PhoneJobOutputUpdate_Error() when error != null:
return error(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneJobOutputUpdate_Output value)  output,required TResult Function( PhoneJobOutputUpdate_Error value)  error,}){
final _that = this;
switch (_that) {
case PhoneJobOutputUpdate_Output():
return output(_that);case PhoneJobOutputUpdate_Error():
return error(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneJobOutputUpdate_Output value)?  output,TResult? Function( PhoneJobOutputUpdate_Error value)?  error,}){
final _that = this;
switch (_that) {
case PhoneJobOutputUpdate_Output() when output != null:
return output(_that);case PhoneJobOutputUpdate_Error() when error != null:
return error(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( PlatformInt64 nextOffset,  bool running,  int? exitCode,  String text)?  output,TResult Function( String message)?  error,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneJobOutputUpdate_Output() when output != null:
return output(_that.nextOffset,_that.running,_that.exitCode,_that.text);case PhoneJobOutputUpdate_Error() when error != null:
return error(_that.message);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( PlatformInt64 nextOffset,  bool running,  int? exitCode,  String text)  output,required TResult Function( String message)  error,}) {final _that = this;
switch (_that) {
case PhoneJobOutputUpdate_Output():
return output(_that.nextOffset,_that.running,_that.exitCode,_that.text);case PhoneJobOutputUpdate_Error():
return error(_that.message);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( PlatformInt64 nextOffset,  bool running,  int? exitCode,  String text)?  output,TResult? Function( String message)?  error,}) {final _that = this;
switch (_that) {
case PhoneJobOutputUpdate_Output() when output != null:
return output(_that.nextOffset,_that.running,_that.exitCode,_that.text);case PhoneJobOutputUpdate_Error() when error != null:
return error(_that.message);case _:
  return null;

}
}

}

/// @nodoc


class PhoneJobOutputUpdate_Output extends PhoneJobOutputUpdate {
  const PhoneJobOutputUpdate_Output({required this.nextOffset, required this.running, this.exitCode, required this.text}): super._();
  

 final  PlatformInt64 nextOffset;
 final  bool running;
 final  int? exitCode;
 final  String text;

/// Create a copy of PhoneJobOutputUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneJobOutputUpdate_OutputCopyWith<PhoneJobOutputUpdate_Output> get copyWith => _$PhoneJobOutputUpdate_OutputCopyWithImpl<PhoneJobOutputUpdate_Output>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneJobOutputUpdate_Output&&(identical(other.nextOffset, nextOffset) || other.nextOffset == nextOffset)&&(identical(other.running, running) || other.running == running)&&(identical(other.exitCode, exitCode) || other.exitCode == exitCode)&&(identical(other.text, text) || other.text == text));
}


@override
int get hashCode => Object.hash(runtimeType,nextOffset,running,exitCode,text);

@override
String toString() {
  return 'PhoneJobOutputUpdate.output(nextOffset: $nextOffset, running: $running, exitCode: $exitCode, text: $text)';
}


}

/// @nodoc
abstract mixin class $PhoneJobOutputUpdate_OutputCopyWith<$Res> implements $PhoneJobOutputUpdateCopyWith<$Res> {
  factory $PhoneJobOutputUpdate_OutputCopyWith(PhoneJobOutputUpdate_Output value, $Res Function(PhoneJobOutputUpdate_Output) _then) = _$PhoneJobOutputUpdate_OutputCopyWithImpl;
@useResult
$Res call({
 PlatformInt64 nextOffset, bool running, int? exitCode, String text
});




}
/// @nodoc
class _$PhoneJobOutputUpdate_OutputCopyWithImpl<$Res>
    implements $PhoneJobOutputUpdate_OutputCopyWith<$Res> {
  _$PhoneJobOutputUpdate_OutputCopyWithImpl(this._self, this._then);

  final PhoneJobOutputUpdate_Output _self;
  final $Res Function(PhoneJobOutputUpdate_Output) _then;

/// Create a copy of PhoneJobOutputUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? nextOffset = null,Object? running = null,Object? exitCode = freezed,Object? text = null,}) {
  return _then(PhoneJobOutputUpdate_Output(
nextOffset: null == nextOffset ? _self.nextOffset : nextOffset // ignore: cast_nullable_to_non_nullable
as PlatformInt64,running: null == running ? _self.running : running // ignore: cast_nullable_to_non_nullable
as bool,exitCode: freezed == exitCode ? _self.exitCode : exitCode // ignore: cast_nullable_to_non_nullable
as int?,text: null == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneJobOutputUpdate_Error extends PhoneJobOutputUpdate {
  const PhoneJobOutputUpdate_Error({required this.message}): super._();
  

 final  String message;

/// Create a copy of PhoneJobOutputUpdate
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneJobOutputUpdate_ErrorCopyWith<PhoneJobOutputUpdate_Error> get copyWith => _$PhoneJobOutputUpdate_ErrorCopyWithImpl<PhoneJobOutputUpdate_Error>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneJobOutputUpdate_Error&&(identical(other.message, message) || other.message == message));
}


@override
int get hashCode => Object.hash(runtimeType,message);

@override
String toString() {
  return 'PhoneJobOutputUpdate.error(message: $message)';
}


}

/// @nodoc
abstract mixin class $PhoneJobOutputUpdate_ErrorCopyWith<$Res> implements $PhoneJobOutputUpdateCopyWith<$Res> {
  factory $PhoneJobOutputUpdate_ErrorCopyWith(PhoneJobOutputUpdate_Error value, $Res Function(PhoneJobOutputUpdate_Error) _then) = _$PhoneJobOutputUpdate_ErrorCopyWithImpl;
@useResult
$Res call({
 String message
});




}
/// @nodoc
class _$PhoneJobOutputUpdate_ErrorCopyWithImpl<$Res>
    implements $PhoneJobOutputUpdate_ErrorCopyWith<$Res> {
  _$PhoneJobOutputUpdate_ErrorCopyWithImpl(this._self, this._then);

  final PhoneJobOutputUpdate_Error _self;
  final $Res Function(PhoneJobOutputUpdate_Error) _then;

/// Create a copy of PhoneJobOutputUpdate
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? message = null,}) {
  return _then(PhoneJobOutputUpdate_Error(
message: null == message ? _self.message : message // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$PhoneLibrarySave {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneLibrarySave);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneLibrarySave()';
}


}

/// @nodoc
class $PhoneLibrarySaveCopyWith<$Res>  {
$PhoneLibrarySaveCopyWith(PhoneLibrarySave _, $Res Function(PhoneLibrarySave) __);
}


/// Adds pattern-matching-related methods to [PhoneLibrarySave].
extension PhoneLibrarySavePatterns on PhoneLibrarySave {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneLibrarySave_Saved value)?  saved,TResult Function( PhoneLibrarySave_Changed value)?  changed,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneLibrarySave_Saved() when saved != null:
return saved(_that);case PhoneLibrarySave_Changed() when changed != null:
return changed(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneLibrarySave_Saved value)  saved,required TResult Function( PhoneLibrarySave_Changed value)  changed,}){
final _that = this;
switch (_that) {
case PhoneLibrarySave_Saved():
return saved(_that);case PhoneLibrarySave_Changed():
return changed(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneLibrarySave_Saved value)?  saved,TResult? Function( PhoneLibrarySave_Changed value)?  changed,}){
final _that = this;
switch (_that) {
case PhoneLibrarySave_Saved() when saved != null:
return saved(_that);case PhoneLibrarySave_Changed() when changed != null:
return changed(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( PhonePromptLibrary library_)?  saved,TResult Function()?  changed,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneLibrarySave_Saved() when saved != null:
return saved(_that.library_);case PhoneLibrarySave_Changed() when changed != null:
return changed();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( PhonePromptLibrary library_)  saved,required TResult Function()  changed,}) {final _that = this;
switch (_that) {
case PhoneLibrarySave_Saved():
return saved(_that.library_);case PhoneLibrarySave_Changed():
return changed();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( PhonePromptLibrary library_)?  saved,TResult? Function()?  changed,}) {final _that = this;
switch (_that) {
case PhoneLibrarySave_Saved() when saved != null:
return saved(_that.library_);case PhoneLibrarySave_Changed() when changed != null:
return changed();case _:
  return null;

}
}

}

/// @nodoc


class PhoneLibrarySave_Saved extends PhoneLibrarySave {
  const PhoneLibrarySave_Saved({required this.library_}): super._();
  

 final  PhonePromptLibrary library_;

/// Create a copy of PhoneLibrarySave
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneLibrarySave_SavedCopyWith<PhoneLibrarySave_Saved> get copyWith => _$PhoneLibrarySave_SavedCopyWithImpl<PhoneLibrarySave_Saved>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneLibrarySave_Saved&&(identical(other.library_, library_) || other.library_ == library_));
}


@override
int get hashCode => Object.hash(runtimeType,library_);

@override
String toString() {
  return 'PhoneLibrarySave.saved(library_: $library_)';
}


}

/// @nodoc
abstract mixin class $PhoneLibrarySave_SavedCopyWith<$Res> implements $PhoneLibrarySaveCopyWith<$Res> {
  factory $PhoneLibrarySave_SavedCopyWith(PhoneLibrarySave_Saved value, $Res Function(PhoneLibrarySave_Saved) _then) = _$PhoneLibrarySave_SavedCopyWithImpl;
@useResult
$Res call({
 PhonePromptLibrary library_
});




}
/// @nodoc
class _$PhoneLibrarySave_SavedCopyWithImpl<$Res>
    implements $PhoneLibrarySave_SavedCopyWith<$Res> {
  _$PhoneLibrarySave_SavedCopyWithImpl(this._self, this._then);

  final PhoneLibrarySave_Saved _self;
  final $Res Function(PhoneLibrarySave_Saved) _then;

/// Create a copy of PhoneLibrarySave
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? library_ = null,}) {
  return _then(PhoneLibrarySave_Saved(
library_: null == library_ ? _self.library_ : library_ // ignore: cast_nullable_to_non_nullable
as PhonePromptLibrary,
  ));
}


}

/// @nodoc


class PhoneLibrarySave_Changed extends PhoneLibrarySave {
  const PhoneLibrarySave_Changed(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneLibrarySave_Changed);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneLibrarySave.changed()';
}


}




/// @nodoc
mixin _$PhoneModelRuleSave {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneModelRuleSave);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneModelRuleSave()';
}


}

/// @nodoc
class $PhoneModelRuleSaveCopyWith<$Res>  {
$PhoneModelRuleSaveCopyWith(PhoneModelRuleSave _, $Res Function(PhoneModelRuleSave) __);
}


/// Adds pattern-matching-related methods to [PhoneModelRuleSave].
extension PhoneModelRuleSavePatterns on PhoneModelRuleSave {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneModelRuleSave_Saved value)?  saved,TResult Function( PhoneModelRuleSave_Changed value)?  changed,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneModelRuleSave_Saved() when saved != null:
return saved(_that);case PhoneModelRuleSave_Changed() when changed != null:
return changed(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneModelRuleSave_Saved value)  saved,required TResult Function( PhoneModelRuleSave_Changed value)  changed,}){
final _that = this;
switch (_that) {
case PhoneModelRuleSave_Saved():
return saved(_that);case PhoneModelRuleSave_Changed():
return changed(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneModelRuleSave_Saved value)?  saved,TResult? Function( PhoneModelRuleSave_Changed value)?  changed,}){
final _that = this;
switch (_that) {
case PhoneModelRuleSave_Saved() when saved != null:
return saved(_that);case PhoneModelRuleSave_Changed() when changed != null:
return changed(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( PlatformInt64 revision)?  saved,TResult Function()?  changed,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneModelRuleSave_Saved() when saved != null:
return saved(_that.revision);case PhoneModelRuleSave_Changed() when changed != null:
return changed();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( PlatformInt64 revision)  saved,required TResult Function()  changed,}) {final _that = this;
switch (_that) {
case PhoneModelRuleSave_Saved():
return saved(_that.revision);case PhoneModelRuleSave_Changed():
return changed();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( PlatformInt64 revision)?  saved,TResult? Function()?  changed,}) {final _that = this;
switch (_that) {
case PhoneModelRuleSave_Saved() when saved != null:
return saved(_that.revision);case PhoneModelRuleSave_Changed() when changed != null:
return changed();case _:
  return null;

}
}

}

/// @nodoc


class PhoneModelRuleSave_Saved extends PhoneModelRuleSave {
  const PhoneModelRuleSave_Saved({required this.revision}): super._();
  

 final  PlatformInt64 revision;

/// Create a copy of PhoneModelRuleSave
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneModelRuleSave_SavedCopyWith<PhoneModelRuleSave_Saved> get copyWith => _$PhoneModelRuleSave_SavedCopyWithImpl<PhoneModelRuleSave_Saved>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneModelRuleSave_Saved&&(identical(other.revision, revision) || other.revision == revision));
}


@override
int get hashCode => Object.hash(runtimeType,revision);

@override
String toString() {
  return 'PhoneModelRuleSave.saved(revision: $revision)';
}


}

/// @nodoc
abstract mixin class $PhoneModelRuleSave_SavedCopyWith<$Res> implements $PhoneModelRuleSaveCopyWith<$Res> {
  factory $PhoneModelRuleSave_SavedCopyWith(PhoneModelRuleSave_Saved value, $Res Function(PhoneModelRuleSave_Saved) _then) = _$PhoneModelRuleSave_SavedCopyWithImpl;
@useResult
$Res call({
 PlatformInt64 revision
});




}
/// @nodoc
class _$PhoneModelRuleSave_SavedCopyWithImpl<$Res>
    implements $PhoneModelRuleSave_SavedCopyWith<$Res> {
  _$PhoneModelRuleSave_SavedCopyWithImpl(this._self, this._then);

  final PhoneModelRuleSave_Saved _self;
  final $Res Function(PhoneModelRuleSave_Saved) _then;

/// Create a copy of PhoneModelRuleSave
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? revision = null,}) {
  return _then(PhoneModelRuleSave_Saved(
revision: null == revision ? _self.revision : revision // ignore: cast_nullable_to_non_nullable
as PlatformInt64,
  ));
}


}

/// @nodoc


class PhoneModelRuleSave_Changed extends PhoneModelRuleSave {
  const PhoneModelRuleSave_Changed(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneModelRuleSave_Changed);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneModelRuleSave.changed()';
}


}




/// @nodoc
mixin _$PhoneModelSelection {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneModelSelection);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneModelSelection()';
}


}

/// @nodoc
class $PhoneModelSelectionCopyWith<$Res>  {
$PhoneModelSelectionCopyWith(PhoneModelSelection _, $Res Function(PhoneModelSelection) __);
}


/// Adds pattern-matching-related methods to [PhoneModelSelection].
extension PhoneModelSelectionPatterns on PhoneModelSelection {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneModelSelection_Direct value)?  direct,TResult Function( PhoneModelSelection_PoolAlias value)?  poolAlias,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneModelSelection_Direct() when direct != null:
return direct(_that);case PhoneModelSelection_PoolAlias() when poolAlias != null:
return poolAlias(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneModelSelection_Direct value)  direct,required TResult Function( PhoneModelSelection_PoolAlias value)  poolAlias,}){
final _that = this;
switch (_that) {
case PhoneModelSelection_Direct():
return direct(_that);case PhoneModelSelection_PoolAlias():
return poolAlias(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneModelSelection_Direct value)?  direct,TResult? Function( PhoneModelSelection_PoolAlias value)?  poolAlias,}){
final _that = this;
switch (_that) {
case PhoneModelSelection_Direct() when direct != null:
return direct(_that);case PhoneModelSelection_PoolAlias() when poolAlias != null:
return poolAlias(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String providerId,  String accountId,  String modelId,  PhoneModelProtocol protocol)?  direct,TResult Function( String poolId,  String aliasId,  PlatformInt64 revision)?  poolAlias,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneModelSelection_Direct() when direct != null:
return direct(_that.providerId,_that.accountId,_that.modelId,_that.protocol);case PhoneModelSelection_PoolAlias() when poolAlias != null:
return poolAlias(_that.poolId,_that.aliasId,_that.revision);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String providerId,  String accountId,  String modelId,  PhoneModelProtocol protocol)  direct,required TResult Function( String poolId,  String aliasId,  PlatformInt64 revision)  poolAlias,}) {final _that = this;
switch (_that) {
case PhoneModelSelection_Direct():
return direct(_that.providerId,_that.accountId,_that.modelId,_that.protocol);case PhoneModelSelection_PoolAlias():
return poolAlias(_that.poolId,_that.aliasId,_that.revision);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String providerId,  String accountId,  String modelId,  PhoneModelProtocol protocol)?  direct,TResult? Function( String poolId,  String aliasId,  PlatformInt64 revision)?  poolAlias,}) {final _that = this;
switch (_that) {
case PhoneModelSelection_Direct() when direct != null:
return direct(_that.providerId,_that.accountId,_that.modelId,_that.protocol);case PhoneModelSelection_PoolAlias() when poolAlias != null:
return poolAlias(_that.poolId,_that.aliasId,_that.revision);case _:
  return null;

}
}

}

/// @nodoc


class PhoneModelSelection_Direct extends PhoneModelSelection {
  const PhoneModelSelection_Direct({required this.providerId, required this.accountId, required this.modelId, required this.protocol}): super._();
  

 final  String providerId;
 final  String accountId;
 final  String modelId;
 final  PhoneModelProtocol protocol;

/// Create a copy of PhoneModelSelection
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneModelSelection_DirectCopyWith<PhoneModelSelection_Direct> get copyWith => _$PhoneModelSelection_DirectCopyWithImpl<PhoneModelSelection_Direct>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneModelSelection_Direct&&(identical(other.providerId, providerId) || other.providerId == providerId)&&(identical(other.accountId, accountId) || other.accountId == accountId)&&(identical(other.modelId, modelId) || other.modelId == modelId)&&(identical(other.protocol, protocol) || other.protocol == protocol));
}


@override
int get hashCode => Object.hash(runtimeType,providerId,accountId,modelId,protocol);

@override
String toString() {
  return 'PhoneModelSelection.direct(providerId: $providerId, accountId: $accountId, modelId: $modelId, protocol: $protocol)';
}


}

/// @nodoc
abstract mixin class $PhoneModelSelection_DirectCopyWith<$Res> implements $PhoneModelSelectionCopyWith<$Res> {
  factory $PhoneModelSelection_DirectCopyWith(PhoneModelSelection_Direct value, $Res Function(PhoneModelSelection_Direct) _then) = _$PhoneModelSelection_DirectCopyWithImpl;
@useResult
$Res call({
 String providerId, String accountId, String modelId, PhoneModelProtocol protocol
});




}
/// @nodoc
class _$PhoneModelSelection_DirectCopyWithImpl<$Res>
    implements $PhoneModelSelection_DirectCopyWith<$Res> {
  _$PhoneModelSelection_DirectCopyWithImpl(this._self, this._then);

  final PhoneModelSelection_Direct _self;
  final $Res Function(PhoneModelSelection_Direct) _then;

/// Create a copy of PhoneModelSelection
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? providerId = null,Object? accountId = null,Object? modelId = null,Object? protocol = null,}) {
  return _then(PhoneModelSelection_Direct(
providerId: null == providerId ? _self.providerId : providerId // ignore: cast_nullable_to_non_nullable
as String,accountId: null == accountId ? _self.accountId : accountId // ignore: cast_nullable_to_non_nullable
as String,modelId: null == modelId ? _self.modelId : modelId // ignore: cast_nullable_to_non_nullable
as String,protocol: null == protocol ? _self.protocol : protocol // ignore: cast_nullable_to_non_nullable
as PhoneModelProtocol,
  ));
}


}

/// @nodoc


class PhoneModelSelection_PoolAlias extends PhoneModelSelection {
  const PhoneModelSelection_PoolAlias({required this.poolId, required this.aliasId, required this.revision}): super._();
  

 final  String poolId;
 final  String aliasId;
 final  PlatformInt64 revision;

/// Create a copy of PhoneModelSelection
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneModelSelection_PoolAliasCopyWith<PhoneModelSelection_PoolAlias> get copyWith => _$PhoneModelSelection_PoolAliasCopyWithImpl<PhoneModelSelection_PoolAlias>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneModelSelection_PoolAlias&&(identical(other.poolId, poolId) || other.poolId == poolId)&&(identical(other.aliasId, aliasId) || other.aliasId == aliasId)&&(identical(other.revision, revision) || other.revision == revision));
}


@override
int get hashCode => Object.hash(runtimeType,poolId,aliasId,revision);

@override
String toString() {
  return 'PhoneModelSelection.poolAlias(poolId: $poolId, aliasId: $aliasId, revision: $revision)';
}


}

/// @nodoc
abstract mixin class $PhoneModelSelection_PoolAliasCopyWith<$Res> implements $PhoneModelSelectionCopyWith<$Res> {
  factory $PhoneModelSelection_PoolAliasCopyWith(PhoneModelSelection_PoolAlias value, $Res Function(PhoneModelSelection_PoolAlias) _then) = _$PhoneModelSelection_PoolAliasCopyWithImpl;
@useResult
$Res call({
 String poolId, String aliasId, PlatformInt64 revision
});




}
/// @nodoc
class _$PhoneModelSelection_PoolAliasCopyWithImpl<$Res>
    implements $PhoneModelSelection_PoolAliasCopyWith<$Res> {
  _$PhoneModelSelection_PoolAliasCopyWithImpl(this._self, this._then);

  final PhoneModelSelection_PoolAlias _self;
  final $Res Function(PhoneModelSelection_PoolAlias) _then;

/// Create a copy of PhoneModelSelection
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? poolId = null,Object? aliasId = null,Object? revision = null,}) {
  return _then(PhoneModelSelection_PoolAlias(
poolId: null == poolId ? _self.poolId : poolId // ignore: cast_nullable_to_non_nullable
as String,aliasId: null == aliasId ? _self.aliasId : aliasId // ignore: cast_nullable_to_non_nullable
as String,revision: null == revision ? _self.revision : revision // ignore: cast_nullable_to_non_nullable
as PlatformInt64,
  ));
}


}

/// @nodoc
mixin _$PhoneRuleSave {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneRuleSave);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneRuleSave()';
}


}

/// @nodoc
class $PhoneRuleSaveCopyWith<$Res>  {
$PhoneRuleSaveCopyWith(PhoneRuleSave _, $Res Function(PhoneRuleSave) __);
}


/// Adds pattern-matching-related methods to [PhoneRuleSave].
extension PhoneRuleSavePatterns on PhoneRuleSave {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneRuleSave_Saved value)?  saved,TResult Function( PhoneRuleSave_Changed value)?  changed,TResult Function( PhoneRuleSave_Invalid value)?  invalid,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneRuleSave_Saved() when saved != null:
return saved(_that);case PhoneRuleSave_Changed() when changed != null:
return changed(_that);case PhoneRuleSave_Invalid() when invalid != null:
return invalid(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneRuleSave_Saved value)  saved,required TResult Function( PhoneRuleSave_Changed value)  changed,required TResult Function( PhoneRuleSave_Invalid value)  invalid,}){
final _that = this;
switch (_that) {
case PhoneRuleSave_Saved():
return saved(_that);case PhoneRuleSave_Changed():
return changed(_that);case PhoneRuleSave_Invalid():
return invalid(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneRuleSave_Saved value)?  saved,TResult? Function( PhoneRuleSave_Changed value)?  changed,TResult? Function( PhoneRuleSave_Invalid value)?  invalid,}){
final _that = this;
switch (_that) {
case PhoneRuleSave_Saved() when saved != null:
return saved(_that);case PhoneRuleSave_Changed() when changed != null:
return changed(_that);case PhoneRuleSave_Invalid() when invalid != null:
return invalid(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( ToolPolicySnapshot snapshot)?  saved,TResult Function()?  changed,TResult Function( String message)?  invalid,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneRuleSave_Saved() when saved != null:
return saved(_that.snapshot);case PhoneRuleSave_Changed() when changed != null:
return changed();case PhoneRuleSave_Invalid() when invalid != null:
return invalid(_that.message);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( ToolPolicySnapshot snapshot)  saved,required TResult Function()  changed,required TResult Function( String message)  invalid,}) {final _that = this;
switch (_that) {
case PhoneRuleSave_Saved():
return saved(_that.snapshot);case PhoneRuleSave_Changed():
return changed();case PhoneRuleSave_Invalid():
return invalid(_that.message);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( ToolPolicySnapshot snapshot)?  saved,TResult? Function()?  changed,TResult? Function( String message)?  invalid,}) {final _that = this;
switch (_that) {
case PhoneRuleSave_Saved() when saved != null:
return saved(_that.snapshot);case PhoneRuleSave_Changed() when changed != null:
return changed();case PhoneRuleSave_Invalid() when invalid != null:
return invalid(_that.message);case _:
  return null;

}
}

}

/// @nodoc


class PhoneRuleSave_Saved extends PhoneRuleSave {
  const PhoneRuleSave_Saved({required this.snapshot}): super._();
  

 final  ToolPolicySnapshot snapshot;

/// Create a copy of PhoneRuleSave
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneRuleSave_SavedCopyWith<PhoneRuleSave_Saved> get copyWith => _$PhoneRuleSave_SavedCopyWithImpl<PhoneRuleSave_Saved>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneRuleSave_Saved&&(identical(other.snapshot, snapshot) || other.snapshot == snapshot));
}


@override
int get hashCode => Object.hash(runtimeType,snapshot);

@override
String toString() {
  return 'PhoneRuleSave.saved(snapshot: $snapshot)';
}


}

/// @nodoc
abstract mixin class $PhoneRuleSave_SavedCopyWith<$Res> implements $PhoneRuleSaveCopyWith<$Res> {
  factory $PhoneRuleSave_SavedCopyWith(PhoneRuleSave_Saved value, $Res Function(PhoneRuleSave_Saved) _then) = _$PhoneRuleSave_SavedCopyWithImpl;
@useResult
$Res call({
 ToolPolicySnapshot snapshot
});




}
/// @nodoc
class _$PhoneRuleSave_SavedCopyWithImpl<$Res>
    implements $PhoneRuleSave_SavedCopyWith<$Res> {
  _$PhoneRuleSave_SavedCopyWithImpl(this._self, this._then);

  final PhoneRuleSave_Saved _self;
  final $Res Function(PhoneRuleSave_Saved) _then;

/// Create a copy of PhoneRuleSave
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? snapshot = null,}) {
  return _then(PhoneRuleSave_Saved(
snapshot: null == snapshot ? _self.snapshot : snapshot // ignore: cast_nullable_to_non_nullable
as ToolPolicySnapshot,
  ));
}


}

/// @nodoc


class PhoneRuleSave_Changed extends PhoneRuleSave {
  const PhoneRuleSave_Changed(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneRuleSave_Changed);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneRuleSave.changed()';
}


}




/// @nodoc


class PhoneRuleSave_Invalid extends PhoneRuleSave {
  const PhoneRuleSave_Invalid({required this.message}): super._();
  

 final  String message;

/// Create a copy of PhoneRuleSave
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneRuleSave_InvalidCopyWith<PhoneRuleSave_Invalid> get copyWith => _$PhoneRuleSave_InvalidCopyWithImpl<PhoneRuleSave_Invalid>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneRuleSave_Invalid&&(identical(other.message, message) || other.message == message));
}


@override
int get hashCode => Object.hash(runtimeType,message);

@override
String toString() {
  return 'PhoneRuleSave.invalid(message: $message)';
}


}

/// @nodoc
abstract mixin class $PhoneRuleSave_InvalidCopyWith<$Res> implements $PhoneRuleSaveCopyWith<$Res> {
  factory $PhoneRuleSave_InvalidCopyWith(PhoneRuleSave_Invalid value, $Res Function(PhoneRuleSave_Invalid) _then) = _$PhoneRuleSave_InvalidCopyWithImpl;
@useResult
$Res call({
 String message
});




}
/// @nodoc
class _$PhoneRuleSave_InvalidCopyWithImpl<$Res>
    implements $PhoneRuleSave_InvalidCopyWith<$Res> {
  _$PhoneRuleSave_InvalidCopyWithImpl(this._self, this._then);

  final PhoneRuleSave_Invalid _self;
  final $Res Function(PhoneRuleSave_Invalid) _then;

/// Create a copy of PhoneRuleSave
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? message = null,}) {
  return _then(PhoneRuleSave_Invalid(
message: null == message ? _self.message : message // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$PhoneSkillListingScope {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneSkillListingScope);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneSkillListingScope()';
}


}

/// @nodoc
class $PhoneSkillListingScopeCopyWith<$Res>  {
$PhoneSkillListingScopeCopyWith(PhoneSkillListingScope _, $Res Function(PhoneSkillListingScope) __);
}


/// Adds pattern-matching-related methods to [PhoneSkillListingScope].
extension PhoneSkillListingScopePatterns on PhoneSkillListingScope {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneSkillListingScope_Personal value)?  personal,TResult Function( PhoneSkillListingScope_Project value)?  project,TResult Function( PhoneSkillListingScope_AllProjects value)?  allProjects,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneSkillListingScope_Personal() when personal != null:
return personal(_that);case PhoneSkillListingScope_Project() when project != null:
return project(_that);case PhoneSkillListingScope_AllProjects() when allProjects != null:
return allProjects(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneSkillListingScope_Personal value)  personal,required TResult Function( PhoneSkillListingScope_Project value)  project,required TResult Function( PhoneSkillListingScope_AllProjects value)  allProjects,}){
final _that = this;
switch (_that) {
case PhoneSkillListingScope_Personal():
return personal(_that);case PhoneSkillListingScope_Project():
return project(_that);case PhoneSkillListingScope_AllProjects():
return allProjects(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneSkillListingScope_Personal value)?  personal,TResult? Function( PhoneSkillListingScope_Project value)?  project,TResult? Function( PhoneSkillListingScope_AllProjects value)?  allProjects,}){
final _that = this;
switch (_that) {
case PhoneSkillListingScope_Personal() when personal != null:
return personal(_that);case PhoneSkillListingScope_Project() when project != null:
return project(_that);case PhoneSkillListingScope_AllProjects() when allProjects != null:
return allProjects(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  personal,TResult Function( String directoryId)?  project,TResult Function()?  allProjects,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneSkillListingScope_Personal() when personal != null:
return personal();case PhoneSkillListingScope_Project() when project != null:
return project(_that.directoryId);case PhoneSkillListingScope_AllProjects() when allProjects != null:
return allProjects();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  personal,required TResult Function( String directoryId)  project,required TResult Function()  allProjects,}) {final _that = this;
switch (_that) {
case PhoneSkillListingScope_Personal():
return personal();case PhoneSkillListingScope_Project():
return project(_that.directoryId);case PhoneSkillListingScope_AllProjects():
return allProjects();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  personal,TResult? Function( String directoryId)?  project,TResult? Function()?  allProjects,}) {final _that = this;
switch (_that) {
case PhoneSkillListingScope_Personal() when personal != null:
return personal();case PhoneSkillListingScope_Project() when project != null:
return project(_that.directoryId);case PhoneSkillListingScope_AllProjects() when allProjects != null:
return allProjects();case _:
  return null;

}
}

}

/// @nodoc


class PhoneSkillListingScope_Personal extends PhoneSkillListingScope {
  const PhoneSkillListingScope_Personal(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneSkillListingScope_Personal);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneSkillListingScope.personal()';
}


}




/// @nodoc


class PhoneSkillListingScope_Project extends PhoneSkillListingScope {
  const PhoneSkillListingScope_Project({required this.directoryId}): super._();
  

 final  String directoryId;

/// Create a copy of PhoneSkillListingScope
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneSkillListingScope_ProjectCopyWith<PhoneSkillListingScope_Project> get copyWith => _$PhoneSkillListingScope_ProjectCopyWithImpl<PhoneSkillListingScope_Project>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneSkillListingScope_Project&&(identical(other.directoryId, directoryId) || other.directoryId == directoryId));
}


@override
int get hashCode => Object.hash(runtimeType,directoryId);

@override
String toString() {
  return 'PhoneSkillListingScope.project(directoryId: $directoryId)';
}


}

/// @nodoc
abstract mixin class $PhoneSkillListingScope_ProjectCopyWith<$Res> implements $PhoneSkillListingScopeCopyWith<$Res> {
  factory $PhoneSkillListingScope_ProjectCopyWith(PhoneSkillListingScope_Project value, $Res Function(PhoneSkillListingScope_Project) _then) = _$PhoneSkillListingScope_ProjectCopyWithImpl;
@useResult
$Res call({
 String directoryId
});




}
/// @nodoc
class _$PhoneSkillListingScope_ProjectCopyWithImpl<$Res>
    implements $PhoneSkillListingScope_ProjectCopyWith<$Res> {
  _$PhoneSkillListingScope_ProjectCopyWithImpl(this._self, this._then);

  final PhoneSkillListingScope_Project _self;
  final $Res Function(PhoneSkillListingScope_Project) _then;

/// Create a copy of PhoneSkillListingScope
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? directoryId = null,}) {
  return _then(PhoneSkillListingScope_Project(
directoryId: null == directoryId ? _self.directoryId : directoryId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneSkillListingScope_AllProjects extends PhoneSkillListingScope {
  const PhoneSkillListingScope_AllProjects(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneSkillListingScope_AllProjects);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneSkillListingScope.allProjects()';
}


}




/// @nodoc
mixin _$PhoneStackOwner {

 String get id;
/// Create a copy of PhoneStackOwner
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneStackOwnerCopyWith<PhoneStackOwner> get copyWith => _$PhoneStackOwnerCopyWithImpl<PhoneStackOwner>(this as PhoneStackOwner, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneStackOwner&&(identical(other.id, id) || other.id == id));
}


@override
int get hashCode => Object.hash(runtimeType,id);

@override
String toString() {
  return 'PhoneStackOwner(id: $id)';
}


}

/// @nodoc
abstract mixin class $PhoneStackOwnerCopyWith<$Res>  {
  factory $PhoneStackOwnerCopyWith(PhoneStackOwner value, $Res Function(PhoneStackOwner) _then) = _$PhoneStackOwnerCopyWithImpl;
@useResult
$Res call({
 String id
});




}
/// @nodoc
class _$PhoneStackOwnerCopyWithImpl<$Res>
    implements $PhoneStackOwnerCopyWith<$Res> {
  _$PhoneStackOwnerCopyWithImpl(this._self, this._then);

  final PhoneStackOwner _self;
  final $Res Function(PhoneStackOwner) _then;

/// Create a copy of PhoneStackOwner
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') @override $Res call({Object? id = null,}) {
  return _then(_self.copyWith(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,
  ));
}

}


/// Adds pattern-matching-related methods to [PhoneStackOwner].
extension PhoneStackOwnerPatterns on PhoneStackOwner {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneStackOwner_Agent value)?  agent,TResult Function( PhoneStackOwner_Bot value)?  bot,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneStackOwner_Agent() when agent != null:
return agent(_that);case PhoneStackOwner_Bot() when bot != null:
return bot(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneStackOwner_Agent value)  agent,required TResult Function( PhoneStackOwner_Bot value)  bot,}){
final _that = this;
switch (_that) {
case PhoneStackOwner_Agent():
return agent(_that);case PhoneStackOwner_Bot():
return bot(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneStackOwner_Agent value)?  agent,TResult? Function( PhoneStackOwner_Bot value)?  bot,}){
final _that = this;
switch (_that) {
case PhoneStackOwner_Agent() when agent != null:
return agent(_that);case PhoneStackOwner_Bot() when bot != null:
return bot(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String id)?  agent,TResult Function( String id)?  bot,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneStackOwner_Agent() when agent != null:
return agent(_that.id);case PhoneStackOwner_Bot() when bot != null:
return bot(_that.id);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String id)  agent,required TResult Function( String id)  bot,}) {final _that = this;
switch (_that) {
case PhoneStackOwner_Agent():
return agent(_that.id);case PhoneStackOwner_Bot():
return bot(_that.id);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String id)?  agent,TResult? Function( String id)?  bot,}) {final _that = this;
switch (_that) {
case PhoneStackOwner_Agent() when agent != null:
return agent(_that.id);case PhoneStackOwner_Bot() when bot != null:
return bot(_that.id);case _:
  return null;

}
}

}

/// @nodoc


class PhoneStackOwner_Agent extends PhoneStackOwner {
  const PhoneStackOwner_Agent({required this.id}): super._();
  

@override final  String id;

/// Create a copy of PhoneStackOwner
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneStackOwner_AgentCopyWith<PhoneStackOwner_Agent> get copyWith => _$PhoneStackOwner_AgentCopyWithImpl<PhoneStackOwner_Agent>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneStackOwner_Agent&&(identical(other.id, id) || other.id == id));
}


@override
int get hashCode => Object.hash(runtimeType,id);

@override
String toString() {
  return 'PhoneStackOwner.agent(id: $id)';
}


}

/// @nodoc
abstract mixin class $PhoneStackOwner_AgentCopyWith<$Res> implements $PhoneStackOwnerCopyWith<$Res> {
  factory $PhoneStackOwner_AgentCopyWith(PhoneStackOwner_Agent value, $Res Function(PhoneStackOwner_Agent) _then) = _$PhoneStackOwner_AgentCopyWithImpl;
@override @useResult
$Res call({
 String id
});




}
/// @nodoc
class _$PhoneStackOwner_AgentCopyWithImpl<$Res>
    implements $PhoneStackOwner_AgentCopyWith<$Res> {
  _$PhoneStackOwner_AgentCopyWithImpl(this._self, this._then);

  final PhoneStackOwner_Agent _self;
  final $Res Function(PhoneStackOwner_Agent) _then;

/// Create a copy of PhoneStackOwner
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,}) {
  return _then(PhoneStackOwner_Agent(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class PhoneStackOwner_Bot extends PhoneStackOwner {
  const PhoneStackOwner_Bot({required this.id}): super._();
  

@override final  String id;

/// Create a copy of PhoneStackOwner
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneStackOwner_BotCopyWith<PhoneStackOwner_Bot> get copyWith => _$PhoneStackOwner_BotCopyWithImpl<PhoneStackOwner_Bot>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneStackOwner_Bot&&(identical(other.id, id) || other.id == id));
}


@override
int get hashCode => Object.hash(runtimeType,id);

@override
String toString() {
  return 'PhoneStackOwner.bot(id: $id)';
}


}

/// @nodoc
abstract mixin class $PhoneStackOwner_BotCopyWith<$Res> implements $PhoneStackOwnerCopyWith<$Res> {
  factory $PhoneStackOwner_BotCopyWith(PhoneStackOwner_Bot value, $Res Function(PhoneStackOwner_Bot) _then) = _$PhoneStackOwner_BotCopyWithImpl;
@override @useResult
$Res call({
 String id
});




}
/// @nodoc
class _$PhoneStackOwner_BotCopyWithImpl<$Res>
    implements $PhoneStackOwner_BotCopyWith<$Res> {
  _$PhoneStackOwner_BotCopyWithImpl(this._self, this._then);

  final PhoneStackOwner_Bot _self;
  final $Res Function(PhoneStackOwner_Bot) _then;

/// Create a copy of PhoneStackOwner
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,}) {
  return _then(PhoneStackOwner_Bot(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$PhoneStackSave {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneStackSave);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneStackSave()';
}


}

/// @nodoc
class $PhoneStackSaveCopyWith<$Res>  {
$PhoneStackSaveCopyWith(PhoneStackSave _, $Res Function(PhoneStackSave) __);
}


/// Adds pattern-matching-related methods to [PhoneStackSave].
extension PhoneStackSavePatterns on PhoneStackSave {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneStackSave_Saved value)?  saved,TResult Function( PhoneStackSave_Changed value)?  changed,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneStackSave_Saved() when saved != null:
return saved(_that);case PhoneStackSave_Changed() when changed != null:
return changed(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneStackSave_Saved value)  saved,required TResult Function( PhoneStackSave_Changed value)  changed,}){
final _that = this;
switch (_that) {
case PhoneStackSave_Saved():
return saved(_that);case PhoneStackSave_Changed():
return changed(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneStackSave_Saved value)?  saved,TResult? Function( PhoneStackSave_Changed value)?  changed,}){
final _that = this;
switch (_that) {
case PhoneStackSave_Saved() when saved != null:
return saved(_that);case PhoneStackSave_Changed() when changed != null:
return changed(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( PhonePromptStack stack)?  saved,TResult Function()?  changed,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneStackSave_Saved() when saved != null:
return saved(_that.stack);case PhoneStackSave_Changed() when changed != null:
return changed();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( PhonePromptStack stack)  saved,required TResult Function()  changed,}) {final _that = this;
switch (_that) {
case PhoneStackSave_Saved():
return saved(_that.stack);case PhoneStackSave_Changed():
return changed();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( PhonePromptStack stack)?  saved,TResult? Function()?  changed,}) {final _that = this;
switch (_that) {
case PhoneStackSave_Saved() when saved != null:
return saved(_that.stack);case PhoneStackSave_Changed() when changed != null:
return changed();case _:
  return null;

}
}

}

/// @nodoc


class PhoneStackSave_Saved extends PhoneStackSave {
  const PhoneStackSave_Saved({required this.stack}): super._();
  

 final  PhonePromptStack stack;

/// Create a copy of PhoneStackSave
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneStackSave_SavedCopyWith<PhoneStackSave_Saved> get copyWith => _$PhoneStackSave_SavedCopyWithImpl<PhoneStackSave_Saved>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneStackSave_Saved&&(identical(other.stack, stack) || other.stack == stack));
}


@override
int get hashCode => Object.hash(runtimeType,stack);

@override
String toString() {
  return 'PhoneStackSave.saved(stack: $stack)';
}


}

/// @nodoc
abstract mixin class $PhoneStackSave_SavedCopyWith<$Res> implements $PhoneStackSaveCopyWith<$Res> {
  factory $PhoneStackSave_SavedCopyWith(PhoneStackSave_Saved value, $Res Function(PhoneStackSave_Saved) _then) = _$PhoneStackSave_SavedCopyWithImpl;
@useResult
$Res call({
 PhonePromptStack stack
});




}
/// @nodoc
class _$PhoneStackSave_SavedCopyWithImpl<$Res>
    implements $PhoneStackSave_SavedCopyWith<$Res> {
  _$PhoneStackSave_SavedCopyWithImpl(this._self, this._then);

  final PhoneStackSave_Saved _self;
  final $Res Function(PhoneStackSave_Saved) _then;

/// Create a copy of PhoneStackSave
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? stack = null,}) {
  return _then(PhoneStackSave_Saved(
stack: null == stack ? _self.stack : stack // ignore: cast_nullable_to_non_nullable
as PhonePromptStack,
  ));
}


}

/// @nodoc


class PhoneStackSave_Changed extends PhoneStackSave {
  const PhoneStackSave_Changed(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneStackSave_Changed);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneStackSave.changed()';
}


}




/// @nodoc
mixin _$PhoneSummaryModel {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneSummaryModel);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneSummaryModel()';
}


}

/// @nodoc
class $PhoneSummaryModelCopyWith<$Res>  {
$PhoneSummaryModelCopyWith(PhoneSummaryModel _, $Res Function(PhoneSummaryModel) __);
}


/// Adds pattern-matching-related methods to [PhoneSummaryModel].
extension PhoneSummaryModelPatterns on PhoneSummaryModel {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneSummaryModel_ThisModel value)?  thisModel,TResult Function( PhoneSummaryModel_Model value)?  model,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneSummaryModel_ThisModel() when thisModel != null:
return thisModel(_that);case PhoneSummaryModel_Model() when model != null:
return model(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneSummaryModel_ThisModel value)  thisModel,required TResult Function( PhoneSummaryModel_Model value)  model,}){
final _that = this;
switch (_that) {
case PhoneSummaryModel_ThisModel():
return thisModel(_that);case PhoneSummaryModel_Model():
return model(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneSummaryModel_ThisModel value)?  thisModel,TResult? Function( PhoneSummaryModel_Model value)?  model,}){
final _that = this;
switch (_that) {
case PhoneSummaryModel_ThisModel() when thisModel != null:
return thisModel(_that);case PhoneSummaryModel_Model() when model != null:
return model(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  thisModel,TResult Function( String providerId,  String modelId)?  model,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneSummaryModel_ThisModel() when thisModel != null:
return thisModel();case PhoneSummaryModel_Model() when model != null:
return model(_that.providerId,_that.modelId);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  thisModel,required TResult Function( String providerId,  String modelId)  model,}) {final _that = this;
switch (_that) {
case PhoneSummaryModel_ThisModel():
return thisModel();case PhoneSummaryModel_Model():
return model(_that.providerId,_that.modelId);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  thisModel,TResult? Function( String providerId,  String modelId)?  model,}) {final _that = this;
switch (_that) {
case PhoneSummaryModel_ThisModel() when thisModel != null:
return thisModel();case PhoneSummaryModel_Model() when model != null:
return model(_that.providerId,_that.modelId);case _:
  return null;

}
}

}

/// @nodoc


class PhoneSummaryModel_ThisModel extends PhoneSummaryModel {
  const PhoneSummaryModel_ThisModel(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneSummaryModel_ThisModel);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneSummaryModel.thisModel()';
}


}




/// @nodoc


class PhoneSummaryModel_Model extends PhoneSummaryModel {
  const PhoneSummaryModel_Model({required this.providerId, required this.modelId}): super._();
  

 final  String providerId;
 final  String modelId;

/// Create a copy of PhoneSummaryModel
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneSummaryModel_ModelCopyWith<PhoneSummaryModel_Model> get copyWith => _$PhoneSummaryModel_ModelCopyWithImpl<PhoneSummaryModel_Model>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneSummaryModel_Model&&(identical(other.providerId, providerId) || other.providerId == providerId)&&(identical(other.modelId, modelId) || other.modelId == modelId));
}


@override
int get hashCode => Object.hash(runtimeType,providerId,modelId);

@override
String toString() {
  return 'PhoneSummaryModel.model(providerId: $providerId, modelId: $modelId)';
}


}

/// @nodoc
abstract mixin class $PhoneSummaryModel_ModelCopyWith<$Res> implements $PhoneSummaryModelCopyWith<$Res> {
  factory $PhoneSummaryModel_ModelCopyWith(PhoneSummaryModel_Model value, $Res Function(PhoneSummaryModel_Model) _then) = _$PhoneSummaryModel_ModelCopyWithImpl;
@useResult
$Res call({
 String providerId, String modelId
});




}
/// @nodoc
class _$PhoneSummaryModel_ModelCopyWithImpl<$Res>
    implements $PhoneSummaryModel_ModelCopyWith<$Res> {
  _$PhoneSummaryModel_ModelCopyWithImpl(this._self, this._then);

  final PhoneSummaryModel_Model _self;
  final $Res Function(PhoneSummaryModel_Model) _then;

/// Create a copy of PhoneSummaryModel
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? providerId = null,Object? modelId = null,}) {
  return _then(PhoneSummaryModel_Model(
providerId: null == providerId ? _self.providerId : providerId // ignore: cast_nullable_to_non_nullable
as String,modelId: null == modelId ? _self.modelId : modelId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$PhoneToolRuleChange {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneToolRuleChange);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneToolRuleChange()';
}


}

/// @nodoc
class $PhoneToolRuleChangeCopyWith<$Res>  {
$PhoneToolRuleChangeCopyWith(PhoneToolRuleChange _, $Res Function(PhoneToolRuleChange) __);
}


/// Adds pattern-matching-related methods to [PhoneToolRuleChange].
extension PhoneToolRuleChangePatterns on PhoneToolRuleChange {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( PhoneToolRuleChange_Turn value)?  turn,TResult Function( PhoneToolRuleChange_Approval value)?  approval,TResult Function( PhoneToolRuleChange_Project value)?  project,TResult Function( PhoneToolRuleChange_Limit value)?  limit,TResult Function( PhoneToolRuleChange_Reset value)?  reset,required TResult orElse(),}){
final _that = this;
switch (_that) {
case PhoneToolRuleChange_Turn() when turn != null:
return turn(_that);case PhoneToolRuleChange_Approval() when approval != null:
return approval(_that);case PhoneToolRuleChange_Project() when project != null:
return project(_that);case PhoneToolRuleChange_Limit() when limit != null:
return limit(_that);case PhoneToolRuleChange_Reset() when reset != null:
return reset(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( PhoneToolRuleChange_Turn value)  turn,required TResult Function( PhoneToolRuleChange_Approval value)  approval,required TResult Function( PhoneToolRuleChange_Project value)  project,required TResult Function( PhoneToolRuleChange_Limit value)  limit,required TResult Function( PhoneToolRuleChange_Reset value)  reset,}){
final _that = this;
switch (_that) {
case PhoneToolRuleChange_Turn():
return turn(_that);case PhoneToolRuleChange_Approval():
return approval(_that);case PhoneToolRuleChange_Project():
return project(_that);case PhoneToolRuleChange_Limit():
return limit(_that);case PhoneToolRuleChange_Reset():
return reset(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( PhoneToolRuleChange_Turn value)?  turn,TResult? Function( PhoneToolRuleChange_Approval value)?  approval,TResult? Function( PhoneToolRuleChange_Project value)?  project,TResult? Function( PhoneToolRuleChange_Limit value)?  limit,TResult? Function( PhoneToolRuleChange_Reset value)?  reset,}){
final _that = this;
switch (_that) {
case PhoneToolRuleChange_Turn() when turn != null:
return turn(_that);case PhoneToolRuleChange_Approval() when approval != null:
return approval(_that);case PhoneToolRuleChange_Project() when project != null:
return project(_that);case PhoneToolRuleChange_Limit() when limit != null:
return limit(_that);case PhoneToolRuleChange_Reset() when reset != null:
return reset(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( bool on_)?  turn,TResult Function( PhoneApproval approval)?  approval,TResult Function( String? project)?  project,TResult Function( PhoneToolLimit limit,  String? text)?  limit,TResult Function()?  reset,required TResult orElse(),}) {final _that = this;
switch (_that) {
case PhoneToolRuleChange_Turn() when turn != null:
return turn(_that.on_);case PhoneToolRuleChange_Approval() when approval != null:
return approval(_that.approval);case PhoneToolRuleChange_Project() when project != null:
return project(_that.project);case PhoneToolRuleChange_Limit() when limit != null:
return limit(_that.limit,_that.text);case PhoneToolRuleChange_Reset() when reset != null:
return reset();case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( bool on_)  turn,required TResult Function( PhoneApproval approval)  approval,required TResult Function( String? project)  project,required TResult Function( PhoneToolLimit limit,  String? text)  limit,required TResult Function()  reset,}) {final _that = this;
switch (_that) {
case PhoneToolRuleChange_Turn():
return turn(_that.on_);case PhoneToolRuleChange_Approval():
return approval(_that.approval);case PhoneToolRuleChange_Project():
return project(_that.project);case PhoneToolRuleChange_Limit():
return limit(_that.limit,_that.text);case PhoneToolRuleChange_Reset():
return reset();}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( bool on_)?  turn,TResult? Function( PhoneApproval approval)?  approval,TResult? Function( String? project)?  project,TResult? Function( PhoneToolLimit limit,  String? text)?  limit,TResult? Function()?  reset,}) {final _that = this;
switch (_that) {
case PhoneToolRuleChange_Turn() when turn != null:
return turn(_that.on_);case PhoneToolRuleChange_Approval() when approval != null:
return approval(_that.approval);case PhoneToolRuleChange_Project() when project != null:
return project(_that.project);case PhoneToolRuleChange_Limit() when limit != null:
return limit(_that.limit,_that.text);case PhoneToolRuleChange_Reset() when reset != null:
return reset();case _:
  return null;

}
}

}

/// @nodoc


class PhoneToolRuleChange_Turn extends PhoneToolRuleChange {
  const PhoneToolRuleChange_Turn({required this.on_}): super._();
  

 final  bool on_;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneToolRuleChange_TurnCopyWith<PhoneToolRuleChange_Turn> get copyWith => _$PhoneToolRuleChange_TurnCopyWithImpl<PhoneToolRuleChange_Turn>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneToolRuleChange_Turn&&(identical(other.on_, on_) || other.on_ == on_));
}


@override
int get hashCode => Object.hash(runtimeType,on_);

@override
String toString() {
  return 'PhoneToolRuleChange.turn(on_: $on_)';
}


}

/// @nodoc
abstract mixin class $PhoneToolRuleChange_TurnCopyWith<$Res> implements $PhoneToolRuleChangeCopyWith<$Res> {
  factory $PhoneToolRuleChange_TurnCopyWith(PhoneToolRuleChange_Turn value, $Res Function(PhoneToolRuleChange_Turn) _then) = _$PhoneToolRuleChange_TurnCopyWithImpl;
@useResult
$Res call({
 bool on_
});




}
/// @nodoc
class _$PhoneToolRuleChange_TurnCopyWithImpl<$Res>
    implements $PhoneToolRuleChange_TurnCopyWith<$Res> {
  _$PhoneToolRuleChange_TurnCopyWithImpl(this._self, this._then);

  final PhoneToolRuleChange_Turn _self;
  final $Res Function(PhoneToolRuleChange_Turn) _then;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? on_ = null,}) {
  return _then(PhoneToolRuleChange_Turn(
on_: null == on_ ? _self.on_ : on_ // ignore: cast_nullable_to_non_nullable
as bool,
  ));
}


}

/// @nodoc


class PhoneToolRuleChange_Approval extends PhoneToolRuleChange {
  const PhoneToolRuleChange_Approval({required this.approval}): super._();
  

 final  PhoneApproval approval;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneToolRuleChange_ApprovalCopyWith<PhoneToolRuleChange_Approval> get copyWith => _$PhoneToolRuleChange_ApprovalCopyWithImpl<PhoneToolRuleChange_Approval>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneToolRuleChange_Approval&&(identical(other.approval, approval) || other.approval == approval));
}


@override
int get hashCode => Object.hash(runtimeType,approval);

@override
String toString() {
  return 'PhoneToolRuleChange.approval(approval: $approval)';
}


}

/// @nodoc
abstract mixin class $PhoneToolRuleChange_ApprovalCopyWith<$Res> implements $PhoneToolRuleChangeCopyWith<$Res> {
  factory $PhoneToolRuleChange_ApprovalCopyWith(PhoneToolRuleChange_Approval value, $Res Function(PhoneToolRuleChange_Approval) _then) = _$PhoneToolRuleChange_ApprovalCopyWithImpl;
@useResult
$Res call({
 PhoneApproval approval
});




}
/// @nodoc
class _$PhoneToolRuleChange_ApprovalCopyWithImpl<$Res>
    implements $PhoneToolRuleChange_ApprovalCopyWith<$Res> {
  _$PhoneToolRuleChange_ApprovalCopyWithImpl(this._self, this._then);

  final PhoneToolRuleChange_Approval _self;
  final $Res Function(PhoneToolRuleChange_Approval) _then;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? approval = null,}) {
  return _then(PhoneToolRuleChange_Approval(
approval: null == approval ? _self.approval : approval // ignore: cast_nullable_to_non_nullable
as PhoneApproval,
  ));
}


}

/// @nodoc


class PhoneToolRuleChange_Project extends PhoneToolRuleChange {
  const PhoneToolRuleChange_Project({this.project}): super._();
  

 final  String? project;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneToolRuleChange_ProjectCopyWith<PhoneToolRuleChange_Project> get copyWith => _$PhoneToolRuleChange_ProjectCopyWithImpl<PhoneToolRuleChange_Project>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneToolRuleChange_Project&&(identical(other.project, project) || other.project == project));
}


@override
int get hashCode => Object.hash(runtimeType,project);

@override
String toString() {
  return 'PhoneToolRuleChange.project(project: $project)';
}


}

/// @nodoc
abstract mixin class $PhoneToolRuleChange_ProjectCopyWith<$Res> implements $PhoneToolRuleChangeCopyWith<$Res> {
  factory $PhoneToolRuleChange_ProjectCopyWith(PhoneToolRuleChange_Project value, $Res Function(PhoneToolRuleChange_Project) _then) = _$PhoneToolRuleChange_ProjectCopyWithImpl;
@useResult
$Res call({
 String? project
});




}
/// @nodoc
class _$PhoneToolRuleChange_ProjectCopyWithImpl<$Res>
    implements $PhoneToolRuleChange_ProjectCopyWith<$Res> {
  _$PhoneToolRuleChange_ProjectCopyWithImpl(this._self, this._then);

  final PhoneToolRuleChange_Project _self;
  final $Res Function(PhoneToolRuleChange_Project) _then;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? project = freezed,}) {
  return _then(PhoneToolRuleChange_Project(
project: freezed == project ? _self.project : project // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class PhoneToolRuleChange_Limit extends PhoneToolRuleChange {
  const PhoneToolRuleChange_Limit({required this.limit, this.text}): super._();
  

 final  PhoneToolLimit limit;
 final  String? text;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$PhoneToolRuleChange_LimitCopyWith<PhoneToolRuleChange_Limit> get copyWith => _$PhoneToolRuleChange_LimitCopyWithImpl<PhoneToolRuleChange_Limit>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneToolRuleChange_Limit&&(identical(other.limit, limit) || other.limit == limit)&&(identical(other.text, text) || other.text == text));
}


@override
int get hashCode => Object.hash(runtimeType,limit,text);

@override
String toString() {
  return 'PhoneToolRuleChange.limit(limit: $limit, text: $text)';
}


}

/// @nodoc
abstract mixin class $PhoneToolRuleChange_LimitCopyWith<$Res> implements $PhoneToolRuleChangeCopyWith<$Res> {
  factory $PhoneToolRuleChange_LimitCopyWith(PhoneToolRuleChange_Limit value, $Res Function(PhoneToolRuleChange_Limit) _then) = _$PhoneToolRuleChange_LimitCopyWithImpl;
@useResult
$Res call({
 PhoneToolLimit limit, String? text
});




}
/// @nodoc
class _$PhoneToolRuleChange_LimitCopyWithImpl<$Res>
    implements $PhoneToolRuleChange_LimitCopyWith<$Res> {
  _$PhoneToolRuleChange_LimitCopyWithImpl(this._self, this._then);

  final PhoneToolRuleChange_Limit _self;
  final $Res Function(PhoneToolRuleChange_Limit) _then;

/// Create a copy of PhoneToolRuleChange
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? limit = null,Object? text = freezed,}) {
  return _then(PhoneToolRuleChange_Limit(
limit: null == limit ? _self.limit : limit // ignore: cast_nullable_to_non_nullable
as PhoneToolLimit,text: freezed == text ? _self.text : text // ignore: cast_nullable_to_non_nullable
as String?,
  ));
}


}

/// @nodoc


class PhoneToolRuleChange_Reset extends PhoneToolRuleChange {
  const PhoneToolRuleChange_Reset(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is PhoneToolRuleChange_Reset);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'PhoneToolRuleChange.reset()';
}


}




/// @nodoc
mixin _$RunHistoryOrigin {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunHistoryOrigin);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'RunHistoryOrigin()';
}


}

/// @nodoc
class $RunHistoryOriginCopyWith<$Res>  {
$RunHistoryOriginCopyWith(RunHistoryOrigin _, $Res Function(RunHistoryOrigin) __);
}


/// Adds pattern-matching-related methods to [RunHistoryOrigin].
extension RunHistoryOriginPatterns on RunHistoryOrigin {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( RunHistoryOrigin_Session value)?  session,TResult Function( RunHistoryOrigin_Schedule value)?  schedule,TResult Function( RunHistoryOrigin_Connector value)?  connector,required TResult orElse(),}){
final _that = this;
switch (_that) {
case RunHistoryOrigin_Session() when session != null:
return session(_that);case RunHistoryOrigin_Schedule() when schedule != null:
return schedule(_that);case RunHistoryOrigin_Connector() when connector != null:
return connector(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( RunHistoryOrigin_Session value)  session,required TResult Function( RunHistoryOrigin_Schedule value)  schedule,required TResult Function( RunHistoryOrigin_Connector value)  connector,}){
final _that = this;
switch (_that) {
case RunHistoryOrigin_Session():
return session(_that);case RunHistoryOrigin_Schedule():
return schedule(_that);case RunHistoryOrigin_Connector():
return connector(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( RunHistoryOrigin_Session value)?  session,TResult? Function( RunHistoryOrigin_Schedule value)?  schedule,TResult? Function( RunHistoryOrigin_Connector value)?  connector,}){
final _that = this;
switch (_that) {
case RunHistoryOrigin_Session() when session != null:
return session(_that);case RunHistoryOrigin_Schedule() when schedule != null:
return schedule(_that);case RunHistoryOrigin_Connector() when connector != null:
return connector(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  session,TResult Function( String occurrenceId)?  schedule,TResult Function( String connectionId)?  connector,required TResult orElse(),}) {final _that = this;
switch (_that) {
case RunHistoryOrigin_Session() when session != null:
return session();case RunHistoryOrigin_Schedule() when schedule != null:
return schedule(_that.occurrenceId);case RunHistoryOrigin_Connector() when connector != null:
return connector(_that.connectionId);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  session,required TResult Function( String occurrenceId)  schedule,required TResult Function( String connectionId)  connector,}) {final _that = this;
switch (_that) {
case RunHistoryOrigin_Session():
return session();case RunHistoryOrigin_Schedule():
return schedule(_that.occurrenceId);case RunHistoryOrigin_Connector():
return connector(_that.connectionId);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  session,TResult? Function( String occurrenceId)?  schedule,TResult? Function( String connectionId)?  connector,}) {final _that = this;
switch (_that) {
case RunHistoryOrigin_Session() when session != null:
return session();case RunHistoryOrigin_Schedule() when schedule != null:
return schedule(_that.occurrenceId);case RunHistoryOrigin_Connector() when connector != null:
return connector(_that.connectionId);case _:
  return null;

}
}

}

/// @nodoc


class RunHistoryOrigin_Session extends RunHistoryOrigin {
  const RunHistoryOrigin_Session(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunHistoryOrigin_Session);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'RunHistoryOrigin.session()';
}


}




/// @nodoc


class RunHistoryOrigin_Schedule extends RunHistoryOrigin {
  const RunHistoryOrigin_Schedule({required this.occurrenceId}): super._();
  

 final  String occurrenceId;

/// Create a copy of RunHistoryOrigin
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$RunHistoryOrigin_ScheduleCopyWith<RunHistoryOrigin_Schedule> get copyWith => _$RunHistoryOrigin_ScheduleCopyWithImpl<RunHistoryOrigin_Schedule>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunHistoryOrigin_Schedule&&(identical(other.occurrenceId, occurrenceId) || other.occurrenceId == occurrenceId));
}


@override
int get hashCode => Object.hash(runtimeType,occurrenceId);

@override
String toString() {
  return 'RunHistoryOrigin.schedule(occurrenceId: $occurrenceId)';
}


}

/// @nodoc
abstract mixin class $RunHistoryOrigin_ScheduleCopyWith<$Res> implements $RunHistoryOriginCopyWith<$Res> {
  factory $RunHistoryOrigin_ScheduleCopyWith(RunHistoryOrigin_Schedule value, $Res Function(RunHistoryOrigin_Schedule) _then) = _$RunHistoryOrigin_ScheduleCopyWithImpl;
@useResult
$Res call({
 String occurrenceId
});




}
/// @nodoc
class _$RunHistoryOrigin_ScheduleCopyWithImpl<$Res>
    implements $RunHistoryOrigin_ScheduleCopyWith<$Res> {
  _$RunHistoryOrigin_ScheduleCopyWithImpl(this._self, this._then);

  final RunHistoryOrigin_Schedule _self;
  final $Res Function(RunHistoryOrigin_Schedule) _then;

/// Create a copy of RunHistoryOrigin
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? occurrenceId = null,}) {
  return _then(RunHistoryOrigin_Schedule(
occurrenceId: null == occurrenceId ? _self.occurrenceId : occurrenceId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class RunHistoryOrigin_Connector extends RunHistoryOrigin {
  const RunHistoryOrigin_Connector({required this.connectionId}): super._();
  

 final  String connectionId;

/// Create a copy of RunHistoryOrigin
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$RunHistoryOrigin_ConnectorCopyWith<RunHistoryOrigin_Connector> get copyWith => _$RunHistoryOrigin_ConnectorCopyWithImpl<RunHistoryOrigin_Connector>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunHistoryOrigin_Connector&&(identical(other.connectionId, connectionId) || other.connectionId == connectionId));
}


@override
int get hashCode => Object.hash(runtimeType,connectionId);

@override
String toString() {
  return 'RunHistoryOrigin.connector(connectionId: $connectionId)';
}


}

/// @nodoc
abstract mixin class $RunHistoryOrigin_ConnectorCopyWith<$Res> implements $RunHistoryOriginCopyWith<$Res> {
  factory $RunHistoryOrigin_ConnectorCopyWith(RunHistoryOrigin_Connector value, $Res Function(RunHistoryOrigin_Connector) _then) = _$RunHistoryOrigin_ConnectorCopyWithImpl;
@useResult
$Res call({
 String connectionId
});




}
/// @nodoc
class _$RunHistoryOrigin_ConnectorCopyWithImpl<$Res>
    implements $RunHistoryOrigin_ConnectorCopyWith<$Res> {
  _$RunHistoryOrigin_ConnectorCopyWithImpl(this._self, this._then);

  final RunHistoryOrigin_Connector _self;
  final $Res Function(RunHistoryOrigin_Connector) _then;

/// Create a copy of RunHistoryOrigin
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? connectionId = null,}) {
  return _then(RunHistoryOrigin_Connector(
connectionId: null == connectionId ? _self.connectionId : connectionId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc
mixin _$RunStatus {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunStatus);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'RunStatus()';
}


}

/// @nodoc
class $RunStatusCopyWith<$Res>  {
$RunStatusCopyWith(RunStatus _, $Res Function(RunStatus) __);
}


/// Adds pattern-matching-related methods to [RunStatus].
extension RunStatusPatterns on RunStatus {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( RunStatus_Running value)?  running,TResult Function( RunStatus_Reconnecting value)?  reconnecting,TResult Function( RunStatus_Lost value)?  lost,TResult Function( RunStatus_Ended value)?  ended,required TResult orElse(),}){
final _that = this;
switch (_that) {
case RunStatus_Running() when running != null:
return running(_that);case RunStatus_Reconnecting() when reconnecting != null:
return reconnecting(_that);case RunStatus_Lost() when lost != null:
return lost(_that);case RunStatus_Ended() when ended != null:
return ended(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( RunStatus_Running value)  running,required TResult Function( RunStatus_Reconnecting value)  reconnecting,required TResult Function( RunStatus_Lost value)  lost,required TResult Function( RunStatus_Ended value)  ended,}){
final _that = this;
switch (_that) {
case RunStatus_Running():
return running(_that);case RunStatus_Reconnecting():
return reconnecting(_that);case RunStatus_Lost():
return lost(_that);case RunStatus_Ended():
return ended(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( RunStatus_Running value)?  running,TResult? Function( RunStatus_Reconnecting value)?  reconnecting,TResult? Function( RunStatus_Lost value)?  lost,TResult? Function( RunStatus_Ended value)?  ended,}){
final _that = this;
switch (_that) {
case RunStatus_Running() when running != null:
return running(_that);case RunStatus_Reconnecting() when reconnecting != null:
return reconnecting(_that);case RunStatus_Lost() when lost != null:
return lost(_that);case RunStatus_Ended() when ended != null:
return ended(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function()?  running,TResult Function( String reason)?  reconnecting,TResult Function( String reason)?  lost,TResult Function( RunOutcome outcome)?  ended,required TResult orElse(),}) {final _that = this;
switch (_that) {
case RunStatus_Running() when running != null:
return running();case RunStatus_Reconnecting() when reconnecting != null:
return reconnecting(_that.reason);case RunStatus_Lost() when lost != null:
return lost(_that.reason);case RunStatus_Ended() when ended != null:
return ended(_that.outcome);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function()  running,required TResult Function( String reason)  reconnecting,required TResult Function( String reason)  lost,required TResult Function( RunOutcome outcome)  ended,}) {final _that = this;
switch (_that) {
case RunStatus_Running():
return running();case RunStatus_Reconnecting():
return reconnecting(_that.reason);case RunStatus_Lost():
return lost(_that.reason);case RunStatus_Ended():
return ended(_that.outcome);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function()?  running,TResult? Function( String reason)?  reconnecting,TResult? Function( String reason)?  lost,TResult? Function( RunOutcome outcome)?  ended,}) {final _that = this;
switch (_that) {
case RunStatus_Running() when running != null:
return running();case RunStatus_Reconnecting() when reconnecting != null:
return reconnecting(_that.reason);case RunStatus_Lost() when lost != null:
return lost(_that.reason);case RunStatus_Ended() when ended != null:
return ended(_that.outcome);case _:
  return null;

}
}

}

/// @nodoc


class RunStatus_Running extends RunStatus {
  const RunStatus_Running(): super._();
  






@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunStatus_Running);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'RunStatus.running()';
}


}




/// @nodoc


class RunStatus_Reconnecting extends RunStatus {
  const RunStatus_Reconnecting({required this.reason}): super._();
  

 final  String reason;

/// Create a copy of RunStatus
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$RunStatus_ReconnectingCopyWith<RunStatus_Reconnecting> get copyWith => _$RunStatus_ReconnectingCopyWithImpl<RunStatus_Reconnecting>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunStatus_Reconnecting&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,reason);

@override
String toString() {
  return 'RunStatus.reconnecting(reason: $reason)';
}


}

/// @nodoc
abstract mixin class $RunStatus_ReconnectingCopyWith<$Res> implements $RunStatusCopyWith<$Res> {
  factory $RunStatus_ReconnectingCopyWith(RunStatus_Reconnecting value, $Res Function(RunStatus_Reconnecting) _then) = _$RunStatus_ReconnectingCopyWithImpl;
@useResult
$Res call({
 String reason
});




}
/// @nodoc
class _$RunStatus_ReconnectingCopyWithImpl<$Res>
    implements $RunStatus_ReconnectingCopyWith<$Res> {
  _$RunStatus_ReconnectingCopyWithImpl(this._self, this._then);

  final RunStatus_Reconnecting _self;
  final $Res Function(RunStatus_Reconnecting) _then;

/// Create a copy of RunStatus
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? reason = null,}) {
  return _then(RunStatus_Reconnecting(
reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class RunStatus_Lost extends RunStatus {
  const RunStatus_Lost({required this.reason}): super._();
  

 final  String reason;

/// Create a copy of RunStatus
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$RunStatus_LostCopyWith<RunStatus_Lost> get copyWith => _$RunStatus_LostCopyWithImpl<RunStatus_Lost>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunStatus_Lost&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,reason);

@override
String toString() {
  return 'RunStatus.lost(reason: $reason)';
}


}

/// @nodoc
abstract mixin class $RunStatus_LostCopyWith<$Res> implements $RunStatusCopyWith<$Res> {
  factory $RunStatus_LostCopyWith(RunStatus_Lost value, $Res Function(RunStatus_Lost) _then) = _$RunStatus_LostCopyWithImpl;
@useResult
$Res call({
 String reason
});




}
/// @nodoc
class _$RunStatus_LostCopyWithImpl<$Res>
    implements $RunStatus_LostCopyWith<$Res> {
  _$RunStatus_LostCopyWithImpl(this._self, this._then);

  final RunStatus_Lost _self;
  final $Res Function(RunStatus_Lost) _then;

/// Create a copy of RunStatus
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? reason = null,}) {
  return _then(RunStatus_Lost(
reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class RunStatus_Ended extends RunStatus {
  const RunStatus_Ended({required this.outcome}): super._();
  

 final  RunOutcome outcome;

/// Create a copy of RunStatus
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$RunStatus_EndedCopyWith<RunStatus_Ended> get copyWith => _$RunStatus_EndedCopyWithImpl<RunStatus_Ended>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is RunStatus_Ended&&(identical(other.outcome, outcome) || other.outcome == outcome));
}


@override
int get hashCode => Object.hash(runtimeType,outcome);

@override
String toString() {
  return 'RunStatus.ended(outcome: $outcome)';
}


}

/// @nodoc
abstract mixin class $RunStatus_EndedCopyWith<$Res> implements $RunStatusCopyWith<$Res> {
  factory $RunStatus_EndedCopyWith(RunStatus_Ended value, $Res Function(RunStatus_Ended) _then) = _$RunStatus_EndedCopyWithImpl;
@useResult
$Res call({
 RunOutcome outcome
});




}
/// @nodoc
class _$RunStatus_EndedCopyWithImpl<$Res>
    implements $RunStatus_EndedCopyWith<$Res> {
  _$RunStatus_EndedCopyWithImpl(this._self, this._then);

  final RunStatus_Ended _self;
  final $Res Function(RunStatus_Ended) _then;

/// Create a copy of RunStatus
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? outcome = null,}) {
  return _then(RunStatus_Ended(
outcome: null == outcome ? _self.outcome : outcome // ignore: cast_nullable_to_non_nullable
as RunOutcome,
  ));
}


}

// dart format on
