INSERT INTO roles (id, name, description)
VALUES
    ('00000000-0000-4000-8000-000000000001', 'User', 'Default role for registered users'),
    ('00000000-0000-4000-8000-000000000002', 'Admin', 'Built-in administrator role');

INSERT INTO permissions (id, name, description)
VALUES
    ('00000000-0000-4000-8000-000000000101', 'users.read', 'Read users'),
    ('00000000-0000-4000-8000-000000000102', 'users.update', 'Update account status'),
    ('00000000-0000-4000-8000-000000000103', 'users.assign_roles', 'Assign roles to users'),
    ('00000000-0000-4000-8000-000000000104', 'roles.read', 'Read roles'),
    ('00000000-0000-4000-8000-000000000105', 'roles.create', 'Create roles'),
    ('00000000-0000-4000-8000-000000000106', 'roles.update', 'Update roles and their permissions'),
    ('00000000-0000-4000-8000-000000000107', 'roles.delete', 'Delete roles'),
    ('00000000-0000-4000-8000-000000000108', 'permissions.read', 'Read the permission catalog');

INSERT INTO role_permissions (role_id, permission_id)
SELECT '00000000-0000-4000-8000-000000000002', id FROM permissions;
