(import_statement) @import_stmt

(class_declaration
  name: (type_identifier) @class_name) @class_decl

(abstract_class_declaration
  name: (type_identifier) @abstract_class_name) @abstract_class_decl

(interface_declaration
  name: (type_identifier) @interface_name) @interface_decl

(function_declaration
  name: (identifier) @func_name) @func_decl
