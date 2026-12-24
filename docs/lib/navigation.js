export function prettyLabel(segment) {
    if(segment === 'api') {
        return 'Modifold API';
    }

    if(segment === 'api-v2') {
        return 'API v2';
    }

    if(segment === 'projects') {
        return 'projects';
    }

    if(segment === 'users') {
        return 'users';
    }

    if(segment === 'tags') {
        return 'tags';
    }

    if(segment === 'contributing') {
        return 'Contributing';
    }

    if(segment === 'guide') {
        return 'Guides';
    }

    if(segment === 'launcher') {
        return 'Modifold Launcher';
    }

    return segment.split('-').map((part) => part.charAt(0).toUpperCase() + part.slice(1)).join(' ');
}

function sortTree(nodes) {
    nodes.sort((a, b) => {
        const orderA = Number.isFinite(a.order) ? a.order : Number.POSITIVE_INFINITY;
        const orderB = Number.isFinite(b.order) ? b.order : Number.POSITIVE_INFINITY;

        return orderA - orderB || a.label.localeCompare(b.label);
    });
    nodes.forEach((node) => sortTree(node.children));
}

export function buildDocsTree(docs) {
    const root = [];

    for(const doc of docs) {
        if(!doc.slug || doc.slug.length === 0) {
            continue;
        }

        let level = root;
        let pathParts = [];

        for(let i = 0; i < doc.slug.length; i++) {
            const segment = doc.slug[i];
            pathParts = [...pathParts, segment];
            const key = pathParts.join('/');
            const href = `/${key}`;
            const isLeaf = i === doc.slug.length - 1;

            let node = level.find((item) => item.key === key);
            if(!node) {
                node = {
                    key,
                    segment,
                    label: isLeaf ? doc.title : prettyLabel(segment),
                    href,
                    children: [],
                    isLeaf,
                    order: doc.order,
                    method: isLeaf ? (doc.method || null) : null,
                };
                level.push(node);
            }

            if(isLeaf) {
                node.label = doc.title;
                node.isLeaf = true;
                node.order = doc.order;
                node.method = doc.method || null;
            }

            node.order = Math.min(node.order, doc.order);
            level = node.children;
        }
    }

    sortTree(root);
    return root;
}

export function flattenDocsTree(tree) {
    const list = [{ href: '/', title: 'Home' }];

    function visit(nodes) {
        for(const node of nodes) {
            if(node.children.length === 0) {
                list.push({
                    href: node.href,
                    title: node.label,
                });
                continue;
            }

            visit(node.children);
        }
    }

    visit(tree);
    return list;
}