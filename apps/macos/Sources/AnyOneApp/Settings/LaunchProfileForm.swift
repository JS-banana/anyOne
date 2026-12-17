import CAnyoneCore

struct LaunchProfileForm: Equatable, Sendable {
  enum Field: CaseIterable, Sendable {
    case name, model, effort, extraArgs, extraEnv, optionAsAlt

    var code: UInt32 {
      switch self {
      case .name: AnyoneProfileName.rawValue
      case .model: AnyoneProfileModel.rawValue
      case .effort: AnyoneProfileEffort.rawValue
      case .extraArgs: AnyoneProfileExtraArgs.rawValue
      case .extraEnv: AnyoneProfileExtraEnv.rawValue
      case .optionAsAlt: AnyoneProfileOptionAsAlt.rawValue
      }
    }

    var title: String {
      switch self {
      case .name: "名称"
      case .model: "模型"
      case .effort: "思考档位"
      case .extraArgs: "额外参数"
      case .extraEnv: "环境变量"
      case .optionAsAlt: "Option 键当 Alt"
      }
    }

    fileprivate var keyPath: WritableKeyPath<LaunchProfileForm, String> {
      switch self {
      case .name: \.name
      case .model: \.model
      case .effort: \.effort
      case .extraArgs: \.extraArgs
      case .extraEnv: \.extraEnv
      case .optionAsAlt: \.optionAsAlt
      }
    }
  }

  static let options: [(String, String, UInt32)] = [
    ("两侧", "true", AnyoneAltBoth.rawValue),
    ("仅左侧", "left", AnyoneAltLeft.rawValue),
    ("仅右侧", "right", AnyoneAltRight.rawValue),
    ("关闭", "false", AnyoneAltNone.rawValue),
  ]

  var name: String
  var model: String
  var effort: String
  var extraArgs: String
  var extraEnv: String
  var optionAsAlt: String

  subscript(_ field: Field) -> String {
    get { self[keyPath: field.keyPath] }
    set { self[keyPath: field.keyPath] = newValue }
  }

  init(_ profile: WorkspaceSnapshot.Profile) {
    name = profile.name
    model = profile.model ?? ""
    effort = profile.effort ?? ""
    extraArgs = profile.extraArgs
    extraEnv = profile.extraEnv
    optionAsAlt = Self.options.first { $0.2 == profile.optionAsAlt }?.1 ?? "true"
  }

  fileprivate init(_ form: AnyoneProfileForm) {
    name = copy(form.name) ?? ""
    model = copy(form.model) ?? ""
    effort = copy(form.effort) ?? ""
    extraArgs = copy(form.extra_args) ?? ""
    extraEnv = copy(form.extra_env) ?? ""
    optionAsAlt = copy(form.option_as_alt) ?? ""
  }

  struct Validation {
    let normalized: LaunchProfileForm
    let preview: String?
    let errors: [Field: String]
    let kindError: String?
  }

  func validate(kind: String, pick: (model: String, effort: String)? = nil) -> Validation? {
    var result: Validation?
    withUnsafeMutablePointer(to: &result) { context in
      withTerminalText(kind) { kind in
        withTerminalText(name) { name in
          withTerminalText(model) { model in
            withTerminalText(effort) { effort in
              withTerminalText(extraArgs) { args in
                withTerminalText(extraEnv) { env in
                  withTerminalText(optionAsAlt) { alt in
                    let form = AnyoneProfileForm(
                      name: name, model: model, effort: effort,
                      extra_args: args, extra_env: env, option_as_alt: alt)
                    if let pick {
                      withTerminalText(pick.model) { chosenModel in
                        withTerminalText(pick.effort) { chosenEffort in
                          _ = anyone_profile_validate_pick(
                            kind, form, chosenModel, chosenEffort, receiveProfileValidation, context
                          )
                        }
                      }
                    } else {
                      _ = anyone_profile_validate(kind, form, receiveProfileValidation, context)
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
    return result
  }
}

private func receiveProfileValidation(
  _ context: UnsafeMutableRawPointer?, _ borrowed: UnsafePointer<AnyoneProfileValidation>?
) {
  guard let context, let result = borrowed?.pointee else { return }
  var errors: [LaunchProfileForm.Field: String] = [:]
  var kindError: String?
  for error in UnsafeBufferPointer(start: result.errors, count: result.error_count) {
    if let field = LaunchProfileForm.Field.allCases.first(where: { $0.code == error.field }) {
      errors[field] = copy(error.reason)
    } else {
      kindError = copy(error.reason)
    }
  }
  context.assumingMemoryBound(to: LaunchProfileForm.Validation?.self).pointee = .init(
    normalized: LaunchProfileForm(result.normalized), preview: copy(result.preview),
    errors: errors, kindError: kindError)
}
